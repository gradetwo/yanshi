//! 工具协议层（设计文档 10 章）。

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use yanshi_core::{
    Atom, AtomKind, Bbox, Changeset, ChangesetId, DocumentState, ErrorCode, ErrorContext, HeadBase,
    ObjectType, Result, YanshiError,
};

use crate::annotations::{
    AnnotationFilter, AnnotationIntent, AnnotationStatus, AnnotationTarget, AnnotationType,
    NewAnnotation,
};
use crate::base64;
use crate::document::{CommitResult, RenderedPreview};
use crate::inflight::InflightOp;
use crate::job::JobStatus;
use crate::service::{DocThumbSize, Workspace};
use crate::timings::{CommitPhases, Phase, ToolTimings};

/// Compact constructor for `YanshiError::new(ErrorCode::$code, ErrorContext::detail(...))`.
macro_rules! err_detail {
    ($code:ident, $msg:expr) => {
        yanshi_core::YanshiError::new(
            yanshi_core::ErrorCode::$code,
            yanshi_core::ErrorContext::detail($msg),
        )
    };
}
pub(crate) use err_detail;

/// 工具分层（10.2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    /// 核心层：默认注册（142 个）。
    Core,
    /// 历史与检查点。
    History,
    /// 变更集与事务。
    Changeset,
    /// 修图。
    Retouch,
    /// 语义工具（外部模型服务）。
    Semantic,
    /// 冲突解决。
    Conflict,
    /// 标注。
    Annotation,
    /// 协作评论与建议。
    Collab,
    /// 结构修改（属性、路径、笔刷）。
    Structure,
    /// 油画 workflow 预设：Core + History + Retouch，笔刷限油画相关。
    Oil,
    /// 水彩 workflow 预设：Core + History，笔刷限水彩相关。
    Watercolor,
    /// 素描 workflow 预设：Core + History，笔刷限铅笔/炭笔相关。
    Sketch,
    /// 水墨 workflow 预设：Core + History，笔刷限书法/墨相关。
    Ink,
    /// 粉彩 workflow 预设：Core + History + Retouch，笔刷限粉彩/粉笔相关。
    Pastel,
    /// 照片修图 workflow 预设：Core + History + Changeset + Retouch + Structure，
    Photo,
    /// 矢量插画 workflow 预设：Core + History + Changeset + Structure，
    Svg,
    /// 参考图只读分析：`reference_trace_region` 等 study 工具组；
    Study,
}

impl Profile {
    /// 全部 profile —— **ALL 包含系统所有功能和工具**（Wang 2026-10-24 裁定
    pub const ALL: [Profile; 17] = [
        Self::Core,
        Self::History,
        Self::Changeset,
        Self::Retouch,
        Self::Semantic,
        Self::Conflict,
        Self::Annotation,
        Self::Collab,
        Self::Structure,
        Self::Oil,
        Self::Watercolor,
        Self::Sketch,
        Self::Ink,
        Self::Pastel,
        Self::Photo,
        Self::Svg,
        Self::Study,
    ];

    /// 字符串名（MCP/HTTP/WS 会话的 `profile` 参数取值）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::History => "history",
            Self::Changeset => "changeset",
            Self::Retouch => "retouch",
            Self::Semantic => "semantic",
            Self::Conflict => "conflict",
            Self::Annotation => "annotation",
            Self::Collab => "collab",
            Self::Structure => "structure",
            Self::Oil => "oil",
            Self::Watercolor => "watercolor",
            Self::Sketch => "sketch",
            Self::Ink => "ink",
            Self::Pastel => "pastel",
            Self::Photo => "photo",
            Self::Svg => "svg",
            Self::Study => "study",
        }
    }

    /// 由字符串解析。
    pub fn parse(text: &str) -> Result<Self> {
        Ok(match text {
            "core" => Self::Core,
            "history" => Self::History,
            "changeset" => Self::Changeset,
            "retouch" => Self::Retouch,
            "semantic" => Self::Semantic,
            "conflict" => Self::Conflict,
            "annotation" => Self::Annotation,
            "collab" => Self::Collab,
            "structure" => Self::Structure,
            "oil" => Self::Oil,
            "watercolor" => Self::Watercolor,
            "sketch" => Self::Sketch,
            "ink" => Self::Ink,
            "pastel" => Self::Pastel,
            "photo" => Self::Photo,
            "svg" => Self::Svg,
            "study" => Self::Study,
            other => {
                return Err(err_detail!(InvalidArgument, format!("未知 profile {other}")))
            }
        })
    }

    /// **已实现**的工具组 ✓（**不含 `semantic`** ✓ —— 按既定裁定它只预留不开发 ✓）。
    pub const IMPLEMENTED: [Profile; 16] = [
        Profile::Core,
        Profile::History,
        Profile::Changeset,
        Profile::Retouch,
        Profile::Conflict,
        Profile::Annotation,
        Profile::Collab,
        Profile::Structure,
        Profile::Oil,
        Profile::Watercolor,
        Profile::Sketch,
        Profile::Ink,
        Profile::Pastel,
        Profile::Photo,
        Profile::Svg,
        Profile::Study,
    ];

    /// **缺省会话的常用集**（Wang 2026-10-24 裁定：「增加一个 default 作为和 ALL 区分，
    pub const DEFAULT: [Profile; 9] = [
        Profile::Core,
        Profile::History,
        Profile::Changeset,
        Profile::Retouch,
        Profile::Annotation,
        Profile::Collab,
        Profile::Conflict,
        Profile::Structure,
        Profile::Photo,
    ];

    /// **解析逗号分隔的 profile 列表** ✓，支持 `all` 简写 ✓。
    pub fn parse_list(text: &str) -> Result<Vec<Profile>> {
        let mut out = Vec::new();
        for name in text
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            if name == "all" {
                out.extend(Profile::IMPLEMENTED);
            } else {
                out.push(Profile::parse(name)?);
            }
        }
        if out.is_empty() {
            return Err(err_detail!(InvalidArgument, "--profile 不能为空 ⇒ 例如 core 或 all"));
        }
        Ok(out)
    }
}

/// 参数类型（用于生成 MCP inputSchema）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    /// 字符串。
    String,
    /// 整数。
    Integer,
    /// 浮点。
    Number,
    /// 布尔。
    Boolean,
    /// 对象。
    Object,
    /// 数组。
    Array,
    /// 任意 JSON 值（用于多态参数，如 `set_property.value` 随 `key` 变化）。
    Any,
}

impl ParamKind {
    /// JSON Schema 的 `type`。
    const fn json_type(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Object => "object",
            Self::Array => "array",
            Self::Any => "any",
        }
    }
}

/// 参数描述。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamSpec {
    /// 参数名。
    pub name: &'static str,
    /// 类型。
    pub kind: ParamKind,
    /// 是否必填。
    pub required: bool,
    /// 说明。
    pub description: &'static str,
}

/// 工具描述。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolSpec {
    /// 工具名（统一前缀分组，10.2）。
    pub name: &'static str,
    /// 所属 profile。
    pub profile: Profile,
    /// 一句话说明。
    pub summary: &'static str,
    /// 是否修改文档（只读工具不产生原子）。
    pub mutating: bool,
    /// 参数。
    pub params: &'static [ParamSpec],
}

impl ToolSpec {
    /// **本工具自己负责建目标文档** ✓ —— 调用入口（MCP / HTTP）**不要**替它预先
    pub fn creates_own_document(&self) -> bool {
        matches!(self.name, "new_document" | "import_project")
    }
}

macro_rules! param {
    ($name:literal, $kind:ident, $required:literal, $desc:literal) => {
        ParamSpec {
            name: $name,
            kind: ParamKind::$kind,
            required: $required,
            description: $desc,
        }
    };
}

/// Q4：所有 `smart_*` 共用的 `clip_to_selection` 参数常量（避免手写复制 11 遍）。
const CLIP_TO_SELECTION_PARAM: ParamSpec = ParamSpec {
    name: "clip_to_selection",
    kind: ParamKind::String,
    required: false,
    description: "只把墨落在该选区里（选区 id，或 latest）；缺省 = 不裁剪。注意：传的 id 必须与建选区时用的名字完全一致（不要自己加 sel- 之类前缀；不确定就用 latest 取最新那个）",
};

/// Q4：预编译的裁剪掩膜（`smart_*` 批量落笔时复用，避免每笔重算选区光栅化 + 羽化）。
#[derive(Clone)]
pub struct PrecomputedClipMask {
    /// 选区 id（缓存键）。
    pub selection_id: String,
    /// 掩膜包围盒左上（画布像素坐标）。
    pub x0: i32,
    /// 掩膜包围盒左上（画布像素坐标）。
    pub y0: i32,
    /// 网格宽（像素）。
    pub width: u32,
    /// 网格高（像素）。
    pub height: u32,
    /// 覆盖率 0.0..1.0，行主序。
    pub data: Vec<f32>,
}

/// 工具调用上下文。
pub struct ToolContext<'a> {
    /// 工作区。
    pub workspace: &'a mut Workspace,
    /// 目标文档。
    pub doc_id: String,
    /// 操作者（与鉴权绑定，12.7）。
    pub actor: String,
    /// 会话。
    pub session: String,
    /// 是否拥有 owner 权限（跨 actor revert，12.5）。
    pub owner: bool,

    /// **这一次提交要带的笔迹标签**（外部需求 `try_stroke` v2 §4.2）。
    pub pending_label: Option<String>,
    /// **组标识**（用户 2026-10-19 裁定）：一组笔共享一个 id ⇒ `revert_group` 整组撤销。
    pub pending_group_id: Option<String>,
    /// **调用者的角色** ✓（Phase 5 ✓）—— **工具层强制**要用的就是它 ✓。
    pub role: crate::token::Role,
    /// 是否等待渲染完成（6.7 `wait_for_render`，默认 true）。
    pub wait_for_render: bool,
    /// **静默：不生成每次调用的预览** ✓（真实用户 §五-5 的"批量静默提交" ✓）。
    pub silent: bool,
    /// **这一笔要不要"给调用方的那张预览 PNG"** ✓（第 5 轮 ✓，P0 预览解耦 ✓）。
    pub preview: bool,
    /// 等待预算（毫秒）。
    pub wait_budget_ms: u64,
    /// 当前时间。
    pub now: i64,
    /// batch 内部使用的变更集 id（5.6）。
    changeset: Option<ChangesetId>,
    /// **batch 的说明文字** ✓（第 724 轮；外部审计 S-02 第 ① 组）
    batch_message: Option<String>,
    /// **本次调用的阶段耗时累计** ✓（外部测试报告 P2）。
    timings: ToolTimings,
    /// **本次调用登记的在飞操作** ✓（外部测试报告 P1）。
    inflight: Option<std::sync::Arc<InflightOp>>,
    /// **诊断采集要的面特有事实** ✓（`collect_diagnostics` 用 ✓）。
    diagnostics_facts: Option<crate::diagnostics::SurfaceFacts>,
    /// Q4：`smart_*` 批量落笔时的裁剪掩膜缓存。
    pub cached_clip_mask: Option<(String, std::sync::Arc<PrecomputedClipMask>)>,
}

impl<'a> ToolContext<'a> {
    /// 构造。
    pub fn new(
        workspace: &'a mut Workspace,
        doc_id: impl Into<String>,
        actor: impl Into<String>,
        session: impl Into<String>,
    ) -> Self {
        Self {
            workspace,
            doc_id: doc_id.into(),
            actor: actor.into(),
            session: session.into(),
            owner: false,
            pending_label: None,
            pending_group_id: None,
            role: crate::token::Role::Owner,
            wait_for_render: true,
            silent: false,
            preview: true,
            wait_budget_ms: 500,
            now: yanshi_core::now_ms(),
            changeset: None,
            batch_message: None,
            timings: ToolTimings::default(),
            inflight: None,
            diagnostics_facts: None,
            cached_clip_mask: None,
        }
    }

    /// **设置调用者角色** ✓（网络入口必须调用 ✓，否则会以 owner 身份运行 ✗）。
    pub fn with_role(mut self, role: crate::token::Role) -> Self {
        self.role = role;
        self
    }

    /// 授予 owner 权限。
    pub fn with_owner(mut self, owner: bool) -> Self {
        self.owner = owner;
        self
    }

    /// 设置等待渲染策略。
    pub fn with_wait_for_render(mut self, wait: bool, budget_ms: u64) -> Self {
        self.wait_for_render = wait;
        self.wait_budget_ms = budget_ms;
        self
    }

    /// 就地设置「是否等到渲染落盘再返回」✓
    pub fn set_wait_for_render(&mut self, wait: bool) {
        self.wait_for_render = wait;
    }

    /// **带上诊断采集要的面特有事实** ✓（构建标识 / 生效配置 / 机密 / 附加计数 ✓）。
    pub fn with_diagnostics_facts(mut self, facts: crate::diagnostics::SurfaceFacts) -> Self {
        self.diagnostics_facts = Some(facts);
        self
    }

    /// 诊断采集要的面特有事实（没设就是 `None` ✓）。
    pub fn diagnostics_facts(&self) -> Option<&crate::diagnostics::SurfaceFacts> {
        self.diagnostics_facts.as_ref()
    }

    fn commit(&mut self, kind: AtomKind, payload: Value) -> Result<CommitResult> {
        if let Err(error) = self.workspace.sync_next_seq_from_disk(&self.doc_id) {
            eprintln!("⚠ 提交前对齐 seq 失败（继续，按内存里的 next_seq）：{error}");
        }
        let mut payload = payload;
        if payload.get("origin").is_none() {
            payload["origin"] = Value::String(origin_of(kind, &payload).to_owned());
        }
        let mut atom = match self.pending_label.take() {
            Some(label) => {
                Atom::new(kind, self.actor.clone(), self.session.clone(), payload).with_label(label)
            }
            None => Atom::new(kind, self.actor.clone(), self.session.clone(), payload),
        };
        if let Some(group_id) = self.pending_group_id.take() {
            atom = atom.with_group_id(group_id);
        }
        if atom.message.is_none() {
            if let Some(message) = self.batch_message.clone() {
                atom.message = Some(message);
            }
        }
        if self.changeset.is_none() {
            if let Some(open) = self.workspace.open_changeset(&self.doc_id, &self.session) {
                self.changeset = Some(open);
            }
        }
        let mut phases = CommitPhases::default();
        let result = match self.changeset.clone() {
            Some(changeset) => {
                let mut results = self.workspace.commit_changeset_timed(
                    &self.doc_id,
                    vec![atom],
                    &self.actor,
                    self.owner,
                    changeset,
                    &mut phases,
                )?;
                results.remove(0)
            }
            None => self.workspace.commit_timed(
                &self.doc_id,
                atom,
                &self.actor,
                self.owner,
                &mut phases,
            )?,
        };
        self.timings.absorb_commit(&phases);
        Ok(result)
    }

    fn commit_changeset(
        &mut self,
        atoms: Vec<Atom>,
        changeset_id: ChangesetId,
    ) -> Result<Vec<CommitResult>> {
        let changeset = self.changeset.clone().unwrap_or(changeset_id);
        let mut phases = CommitPhases::default();
        let results = self.workspace.commit_changeset_timed(
            &self.doc_id,
            atoms,
            &self.actor,
            self.owner,
            changeset,
            &mut phases,
        )?;
        self.timings.absorb_commit(&phases);
        Ok(results)
    }

    /// **记一段阶段耗时** ✓（P2）：调用点形如
    pub fn time(&mut self, phase: Phase, started: std::time::Instant) {
        self.timings.add(phase, started.elapsed());
    }

    /// 记一次"向渲染层要区域" ✓（**∴ 供判据用语义计数替代墙钟 ✓**）。
    pub fn count_region_render(&mut self) {
        self.timings.count_region_render();
    }

    /// 本次调用已累计的阶段耗时（观察用 ✓）。
    pub fn timings(&self) -> &ToolTimings {
        &self.timings
    }

    /// 本次调用登记的在飞操作（没有则 `None` ✓）。
    pub fn inflight_op(&self) -> Option<&std::sync::Arc<InflightOp>> {
        self.inflight.as_ref()
    }

    /// 是否已被请求取消 ✓。
    pub fn cancellation_requested(&self) -> bool {
        self.inflight
            .as_ref()
            .map(|op| op.cancel_requested())
            .unwrap_or(false)
    }

    /// **协作式取消的安全点检查** ✓（外部测试报告 P1）。
    pub fn check_cancelled(&self) -> Result<()> {
        if self.cancellation_requested() {
            if let Some(op) = &self.inflight {
                return Err(op.cancelled_error(yanshi_core::now_ms()));
            }
        }
        Ok(())
    }
}

/// 白名单收窄的触发判据（Wang 2026-10-24 两轮裁定的合成口径）。
fn whitelist_for(requested: &BTreeSet<Profile>) -> Option<BTreeSet<&'static str>> {
    if !requested.contains(&Profile::Photo) && !requested.contains(&Profile::Svg) {
        return None;
    }
    let named_compositions: [BTreeSet<Profile>; 3] = [
        Profile::ALL.iter().copied().collect(),
        Profile::IMPLEMENTED.iter().copied().collect(),
        Profile::DEFAULT.iter().copied().collect(),
    ];
    if named_compositions.iter().any(|set| set == requested) {
        return None;
    }
    let mut allowlist = BTreeSet::new();
    if requested.contains(&Profile::Photo) {
        allowlist.extend(PHOTO_TOOLS.iter().copied());
    }
    if requested.contains(&Profile::Svg) {
        allowlist.extend(SVG_TOOLS.iter().copied());
    }
    Some(allowlist)
}

/// 把分层展开集与白名单求交（设计 §7 公式后半段）。
fn apply_allowlist(
    tools: Vec<ToolSpec>,
    allowlist: &BTreeSet<&'static str>,
    requested: &BTreeSet<Profile>,
) -> Vec<ToolSpec> {
    let narrowed: Vec<ToolSpec> = tools
        .into_iter()
        .filter(|tool| allowlist.contains(tool.name))
        .collect();
    assert!(
        !narrowed.is_empty(),
        "profile 组成冲突：请求 {:?} 的分层展开集与白名单求交为空（求交为空），拒绝生成空注册表",
        requested
            .iter()
            .map(|profile| profile.as_str())
            .collect::<Vec<_>>()
    );
    narrowed
}

/// 工具注册表。
#[derive(Debug, Clone)]
pub struct ToolRegistry {
    tools: Vec<ToolSpec>,
    profiles: BTreeSet<Profile>,
    /// 本注册表生效的白名单：`Some` 表示构造时按 Photo/Svg 白名单收窄过
    tool_allowlist: Option<BTreeSet<&'static str>>,
}

/// profile 展开规则（`with_profiles` 与查询过滤共用 —— 同一规则只写一处）。
fn expand_profiles(profiles: &[Profile]) -> BTreeSet<Profile> {
    let mut enabled: BTreeSet<Profile> = BTreeSet::new();
    for profile in profiles.iter().copied() {
        enabled.insert(profile);
        match profile {
            Profile::Oil | Profile::Pastel => {
                enabled.insert(Profile::History);
                enabled.insert(Profile::Retouch);
            }
            Profile::Watercolor | Profile::Sketch | Profile::Ink => {
                enabled.insert(Profile::History);
            }
            Profile::Photo => {
                enabled.insert(Profile::History);
                enabled.insert(Profile::Changeset);
                enabled.insert(Profile::Retouch);
                enabled.insert(Profile::Structure);
            }
            Profile::Svg => {
                enabled.insert(Profile::History);
                enabled.insert(Profile::Changeset);
                enabled.insert(Profile::Structure);
            }
            _ => {}
        }
    }
    enabled.insert(Profile::Core);
    enabled
}

/// `tools/list` 查询参数（全部可选；全不传 = 今天的行为）。
pub struct ToolsListQuery {
    /// 子串（名称 + 描述）。
    pub q: Option<String>,
    /// 请求的 profile（展开后过滤）。
    pub profiles: Option<Vec<Profile>>,
    /// 每页条数（缺省 = 全部）。
    pub limit: Option<usize>,
    /// 起始下标（缺省 = 0）。
    pub offset: Option<usize>,
}

impl ToolsListQuery {
    /// 全不传？
    pub fn is_empty(&self) -> bool {
        self.q.is_none() && self.profiles.is_none() && self.limit.is_none() && self.offset.is_none()
    }

    /// 从 JSON 对象解析（MCP `tools/list` 的 `params`；未知字段忽略）。
    pub fn from_json(params: &Value) -> std::result::Result<Self, String> {
        let object = match params.as_object() {
            Some(map) => map,
            None => return Err("tools/list 参数必须是 JSON 对象".to_owned()),
        };
        let q = match object.get("q") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => return Err("tools/list 的 q 必须是字符串".to_owned()),
        };
        let profiles = match object.get("profile") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(vec![parse_profile(text)?]),
            Some(Value::Array(items)) => {
                let mut parsed = Vec::new();
                for item in items {
                    match item.as_str() {
                        Some(text) => parsed.push(parse_profile(text)?),
                        None => {
                            return Err("tools/list 的 profile 数组元素必须是字符串".to_owned());
                        }
                    }
                }
                Some(parsed)
            }
            Some(_) => return Err("tools/list 的 profile 必须是字符串或字符串数组".to_owned()),
        };
        let limit = parse_non_negative(object.get("limit"), "limit")?;
        let offset = parse_non_negative(object.get("offset"), "offset")?;
        Ok(Self {
            q,
            profiles,
            limit,
            offset,
        })
    }
}

/// 解析 profile 名（未知名 ⇒ 错，错里带上名字）。
fn parse_profile(text: &str) -> std::result::Result<Profile, String> {
    Profile::parse(text).map_err(|_| format!("tools/list 的 profile 未知：{text}"))
}

/// 解析非负整数参数（缺省 = 不传；负数／非整数／非数字 ⇒ 错）。
fn parse_non_negative(
    value: Option<&Value>,
    name: &str,
) -> std::result::Result<Option<usize>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => match number.as_u64() {
            Some(n) => usize::try_from(n)
                .map(Some)
                .map_err(|_| format!("tools/list 的 {name} 超出范围")),
            None => Err(format!("tools/list 的 {name} 必须是非负整数")),
        },
        Some(_) => Err(format!("tools/list 的 {name} 必须是非负整数")),
    }
}

impl ToolRegistry {
    /// 核心层（默认注册，142 个）。
    pub fn core() -> Self {
        Self::with_profiles(&[Profile::Core])
    }

    /// 按 profile 启用工具集。
    pub fn with_profiles(profiles: &[Profile]) -> Self {
        let enabled = expand_profiles(profiles);
        let mut tools: Vec<ToolSpec> = ALL_TOOLS
            .iter()
            .copied()
            .filter(|tool| enabled.contains(&tool.profile))
            .collect();
        tools.sort_by_key(|tool| (tool.profile, tool.name));
        let requested: BTreeSet<Profile> = profiles.iter().copied().collect();
        let tool_allowlist = whitelist_for(&requested);
        let tools = match &tool_allowlist {
            Some(allowlist) => apply_allowlist(tools, allowlist, &requested),
            None => tools,
        };
        Self {
            tools,
            profiles: enabled,
            tool_allowlist,
        }
    }

    /// 全量工具（核心 + 全部扩展组）。
    pub fn full() -> Self {
        Self::with_profiles(&Profile::ALL)
    }

    /// 已注册工具。
    pub fn tools(&self) -> &[ToolSpec] {
        &self.tools
    }

    /// 已启用的 profile。
    pub fn profiles(&self) -> &BTreeSet<Profile> {
        &self.profiles
    }

    /// 本注册表生效的白名单（`Some` = 构造时已按白名单收窄，见 `with_profiles`）。
    pub fn tool_allowlist(&self) -> Option<&BTreeSet<&'static str>> {
        self.tool_allowlist.as_ref()
    }

    /// 工具数量。
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// 按名查找。
    pub fn get(&self, name: &str) -> Option<&ToolSpec> {
        self.tools.iter().find(|tool| tool.name == name)
    }

    /// 单个工具的清单条目（`tools_list_json` 与 `tools_list_filtered` 共用）。
    fn tool_list_value(&self, tool: &ToolSpec) -> Value {
        slim_tool_value(tool)
    }

    /// **工具清单 JSON（带查询）** —— `tools_list_json` 的过滤版。
    pub fn tools_list_filtered(&self, query: &ToolsListQuery) -> Value {
        let mut tools: Vec<&ToolSpec> = self.tools().iter().collect();
        if let Some(needle) = &query.q {
            let needle = needle.to_lowercase();
            tools.retain(|tool| {
                tool.name.to_lowercase().contains(&needle)
                    || tool.summary.to_lowercase().contains(&needle)
            });
        }
        if let Some(profiles) = &query.profiles {
            let allowed: BTreeSet<&str> = ToolRegistry::with_profiles(profiles)
                .tools()
                .iter()
                .map(|tool| tool.name)
                .collect();
            tools.retain(|tool| allowed.contains(tool.name));
        }
        let total = tools.len();
        let offset = query.offset.unwrap_or(0);
        let limit = query.limit.unwrap_or(total);
        let page: Vec<Value> = tools
            .iter()
            .skip(offset)
            .take(limit)
            .map(|tool| self.tool_list_value(tool))
            .collect();
        let mut out = json!({
            "tools": page,
            "profiles": self.profiles().iter().map(|profile| profile.as_str()).collect::<Vec<_>>(),
        });
        if !query.is_empty() {
            out["total"] = json!(total);
        }
        out
    }

    /// **工具清单 JSON** ✓ —— HTTP 的 `GET /api/tools` 与 MCP 的 `tools/list` **必须逐字相同** ✗。
    pub fn tools_list_json(&self) -> Value {
        let tools: Vec<Value> = self
            .tools()
            .iter()
            .map(|tool| self.tool_list_value(tool))
            .collect();
        json!({
            "tools": tools,
            "profiles": self.profiles().iter().map(|profile| profile.as_str()).collect::<Vec<_>>(),
        })
    }

    /// MCP `tools/list` 用的 JSON Schema（**HTTP 的 `GET /api/tools` 也用它** ✓ —— 见上 ✓）。
    pub fn input_schema(&self, name: &str) -> Option<Value> {
        let tool = self.get(name)?;
        Some(input_schema(tool))
    }

    /// 调用工具；返回 10.1 或 5.7 形状的 JSON。
    pub fn call(&self, ctx: &mut ToolContext<'_>, name: &str, args: &Value) -> Value {
        let call_started = std::time::Instant::now();
        let name = match name {
            "undo" => "undo_last",
            "redo" => "redo_last",
            other => other,
        };
        let Some(spec) = self.get(name) else {
            return error_response(&YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail(format!(
                    "未知工具 {name} —— 可能是拼错，也可能是它所属的组**没有启用** ✓。\
                     当前启用的组：{}。\
                     要看清单 ⇒ HTTP `GET /api/tools`，或 MCP `tools/list`（精简发现）；\
                     要某工具的完整参数面与示例 ⇒ `yanshi_help` 或 `GET /api/tools/{{name}}`；\
                     要用上全部已实现的组 ⇒ 启动时给 `--profile all` ✓",
                    self.profiles()
                        .iter()
                        .map(|profile| profile.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            ));
        };
        if spec.mutating && !ctx.role.can_edit() {
            return error_response(&err_detail!(PermissionDenied, format!("该 token 的角色是 {}，不允许调用会改动文档的工具 {name}（读类工具不受限）", ctx.role.as_str())));
        }
        if let Err(error) = validate_args(spec, args) {
            let error = if name == "brush_stroke" {
                missing_layer_id_with_layers(ctx, error)
            } else {
                error
            };
            return error_response(&error);
        }
        ctx.timings.reset();
        ctx.timings.add(Phase::Prep, call_started.elapsed());
        let guard = if spec.mutating {
            let registry = ctx.workspace.inflight().clone();
            match registry.begin(&ctx.doc_id, spec.name, &ctx.actor, &ctx.session, ctx.now) {
                Ok(guard) => Some(guard),
                Err(busy) => return error_response(&busy),
            }
        } else {
            None
        };
        let previous_inflight = ctx.inflight.take();
        if let Some(op) = guard.as_ref() {
            ctx.inflight = Some(std::sync::Arc::clone(op.op()));
        }
        let head_before = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| document.head_seq());
        let outcome = dispatch(spec, ctx, args);
        let auto_bake_section = match &outcome {
            Ok(_) => evaluate_auto_bake(ctx, name, head_before),
            Err(_) => None,
        };
        ctx.inflight = previous_inflight;
        drop(guard);
        let mut response = match outcome {
            Ok(value) => ok_response(value),
            Err(error) => {
                let mut response = error_response(&error);
                if spec.mutating {
                    if let Some(changeset) = ctx.workspace.transaction(&ctx.doc_id, &ctx.session) {
                        let outcome = revert_changeset_atoms(ctx, &changeset);
                        ctx.workspace.close_transaction(&ctx.doc_id, &ctx.session);
                        let (reverted, ok) = match outcome {
                            Ok((count, _)) => (count, true),
                            Err(_) => (0, false),
                        };
                        response["rolled_back"] = json!({
                            "changeset_id": changeset,
                            "reverted": reverted,
                            "ok": ok,
                        });
                    }
                }
                response
            }
        };
        attach_timings(&mut response, &ctx.timings.report(call_started.elapsed()));
        attach_ms_per_stroke_avg(&mut response, name);
        if let Some(section) = auto_bake_section {
            if section.get("status").and_then(Value::as_str) == Some("baked") {
                if let Some(bake_seq) = section.get("bake_atom_seq").and_then(Value::as_u64) {
                    if response.get("head").and_then(Value::as_u64).is_some() {
                        response["head"] = json!(bake_seq);
                    }
                }
            }
            response["auto_bake"] = section;
        }
        crate::diagnostics::record_tool_result(name, &response);
        if response.get("ok").and_then(Value::as_bool) == Some(false) {
            let code = response
                .get("error_code")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let detail = response
                .get("context")
                .and_then(|context| context.get("detail"))
                .and_then(Value::as_str)
                .unwrap_or("");
            crate::diagnostics::log_line(format!("tool {name} 失败：{code} {detail}"));
        }
        response
    }
}

/// **每笔均值**（预算字段收缩版：只加回执字段，不新增工具与参数）。
fn ms_per_stroke_avg(total_ms: f64, strokes: u64) -> f64 {
    if strokes == 0 {
        0.0
    } else {
        (total_ms / strokes as f64 * 1000.0).round() / 1000.0
    }
}

/// 在回执上附加 `ms_per_stroke_avg`（只对 `describe_canvas` 与 `batch`）。
fn attach_ms_per_stroke_avg(value: &mut Value, name: &str) {
    let Value::Object(map) = value else {
        return;
    };
    let Some(total_ms) = map
        .get("timings")
        .and_then(|timings| timings.get("total_ms"))
        .and_then(Value::as_f64)
    else {
        return;
    };
    let strokes = match name {
        "describe_canvas" => map
            .get("counts")
            .and_then(|counts| counts.get("atoms"))
            .and_then(Value::as_u64),
        "batch" => map.get("stroke_calls").and_then(Value::as_u64),
        _ => None,
    };
    if let Some(strokes) = strokes {
        map.insert(
            "ms_per_stroke_avg".to_owned(),
            json!(ms_per_stroke_avg(total_ms, strokes)),
        );
    }
}

/// 把 `timings` 附到工具结果 JSON 上 ✓（对象才附 ✓；非对象原样返回 ✓）。
fn attach_timings(value: &mut Value, timings: &Value) {
    if let Value::Object(map) = value {
        map.insert("timings".to_owned(), timings.clone());
    }
}

/// `{"ok": true, ...}`。
pub fn ok_response(fields: Value) -> Value {
    let mut object = Map::new();
    object.insert("ok".to_owned(), Value::Bool(true));
    if let Value::Object(map) = fields {
        for (key, value) in map {
            object.insert(key, value);
        }
    }
    Value::Object(object)
}

/// 5.7 错误响应。
pub fn error_response(error: &YanshiError) -> Value {
    error.to_response()
}

/// 预览信息来源：新渲染（含尺寸与哈希）或已缓存地址。
#[derive(Debug, Clone, PartialEq)]
pub enum PreviewInfo {
    /// 本次渲染产生的预览。
    Fresh(Box<RenderedPreview>),
    /// 之前渲染留下的地址（避免只读工具重新渲染）。
    Cached(String),
}

impl PreviewInfo {
    /// 10.1 的 `preview` 字段。
    pub fn to_json(&self) -> Value {
        match self {
            Self::Fresh(preview) => json!({
                "thumb_url": preview.url,
                "blob_hash": preview.blob_hash,
                "mime_type": preview.mime_type,
                "width": preview.width,
                "height": preview.height,
                "warnings": preview.warnings,
            }),
            Self::Cached(url) => json!({"thumb_url": url, "warnings": []}),
        }
    }

    /// 取回地址。
    pub fn url(&self) -> &str {
        match self {
            Self::Fresh(preview) => &preview.url,
            Self::Cached(url) => url,
        }
    }
}

/// 10.1 成功返回格式。
pub fn commit_response(
    result: &CommitResult,
    preview: Option<&PreviewInfo>,
    job_status: Option<&str>,
    suggestions: Vec<Value>,
) -> Value {
    let mut response = json!({
        "ok": true,
        "atom_id": result.atom_id,
        "seq": result.seq,
        "duplicate": result.duplicate,
        "changeset_id": result.changeset_id,
        "head": result.head_seq,
        "dirty_kind": result.dirty_kind,
        "dirty_bbox": result.dirty_bbox,
        "dirty_tiles": result.dirty_tiles.len(),
        "preview": preview.map(PreviewInfo::to_json),
        "job_id": result.job_id,
        "job_status": job_status,
        "warnings": result.warnings,
        "suggestions": suggestions,
        "snapshotted": result.snapshotted,
    });
    if let Some(status) = &result.memory_status {
        response["memory_status"] = json!(status);
    }
    response
}

fn input_schema(tool: &ToolSpec) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for param in tool.params {
        let mut schema = match param.kind {
            ParamKind::Any => json!({"description": param.description}),
            _ => json!({"type": param.kind.json_type(), "description": param.description}),
        };
        if let Value::Object(map) = &mut schema {
            if param.kind == ParamKind::Object {
                map.insert("additionalProperties".to_owned(), Value::Bool(true));
            }
            if param.kind == ParamKind::Array {
                map.insert("items".to_owned(), json!({}));
            }
        }
        properties.insert(param.name.to_owned(), schema);
        if param.required {
            required.push(Value::String(param.name.to_owned()));
        }
    }
    if tool.name == "brush_stroke" {
        if let Some(Value::Object(param)) = properties.get_mut("brush_params") {
            if let Some(Value::String(description)) = param.get_mut("description") {
                description.push_str("\n\n");
                description.push_str(&brush_params_catalog_text());
            }
        }
    }
    json!({
        "name": tool.name,
        "description": tool.summary,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        }
    })
}

/// **两级帮助的裁剪口径**（director-desk `conciseSchema` 同款规则）：
fn trim_long_descriptions(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(description)) = map.get_mut("description") {
                if description.chars().count() > 240 {
                    let truncated: String = description.chars().take(239).collect();
                    *description = format!("{truncated}…");
                }
            }
            for (_, child) in map.iter_mut() {
                trim_long_descriptions(child);
            }
        }
        Value::Array(items) => {
            for child in items.iter_mut() {
                trim_long_descriptions(child);
            }
        }
        _ => {}
    }
}

/// 一句话摘要查表（`TOOL_SHORT_SUMMARIES`）。没有表项时返回 `None`，
fn short_summary(name: &str) -> Option<&'static str> {
    TOOL_SHORT_SUMMARIES
        .iter()
        .find(|(tool, _)| *tool == name)
        .map(|(_, summary)| *summary)
}

/// 单个工具的**精简发现条目**（`tool_list_value` 与 `yanshi_help` 的 `full: false` 共用，
fn slim_tool_value(tool: &ToolSpec) -> Value {
    let mut value = input_schema(tool);
    value["description"] = json!(short_summary(tool.name).unwrap_or(tool.summary));
    if let Some(schema) = value.get_mut("inputSchema") {
        if let Some(object) = schema.as_object_mut() {
            object.remove("description");
        }
        trim_long_descriptions(schema);
    }
    value
}

/// 单个工具的**完整契约**（`yanshi_help` 的 `names` 模式与 HTTP `GET /api/tools/{name}` 共用，
pub fn tool_full_value(name: &str) -> Option<Value> {
    let tool = tools_registry::ALL_TOOLS
        .iter()
        .find(|tool| tool.name == name)?;
    let mut value = input_schema(tool);
    if let Some((_, example)) = TOOL_EXAMPLES.iter().find(|(n, _)| *n == name) {
        if let Ok(parsed) = serde_json::from_str::<Value>(example) {
            value["example"] = parsed;
        }
    }
    Some(value)
}

const NO_PARAMS: &[ParamSpec] = &[];

fn args_object(args: &Value) -> Result<&Map<String, Value>> {
    args.as_object().ok_or_else(|| {
        err_detail!(InvalidArgument, "工具参数必须是 JSON 对象")
    })
}

/// 读取必需数组参数（返回数组元素的克隆，避免借用冲突）。
fn require_array(args: &Value, key: &str) -> Result<Vec<Value>> {
    args.get(key)
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| {
            err_detail!(InvalidArgument, format!("缺少必需参数 {key}（应为数组）"))
        })
}

fn require_str(args: &Value, key: &str) -> Result<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| missing(key))
}

fn optional_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn require_object<'a>(args: &'a Value, key: &str) -> Result<&'a Value> {
    args.get(key)
        .filter(|value| value.is_object() || value.is_array())
        .ok_or_else(|| missing(key))
}

/// 取出**计数族**的可选参数（`limit`／`offset`／`since_seq`／`to_seq` 这类 ✓）。
fn optional_count(args: &Value, key: &str) -> Result<Option<u64>> {
    let Some(value) = args.get(key) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    if let Some(number) = value.as_u64() {
        return Ok(Some(number));
    }
    if let Some(number) = value.as_f64() {
        if number.fract() == 0.0 && number >= 0.0 && number < u64::MAX as f64 {
            return Ok(Some(number as u64));
        }
    }
    Err(err_detail!(InvalidArgument, format!("参数 {key} 必须是不小于 0 的整数（它是计数／序号，不能是负数或小数），得到 {value}；要「从头开始」就**别传这个参数**（缺省即 0），传 0 也可以")))
}

fn optional_bool(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(Value::as_bool)
}

/// return_image 统一语义（feedback5-feat-return-image，与 render_region 的既有
pub(super) const RETURN_IMAGE_DEFAULT_MAX_PX: u64 = 512;
pub(super) const RETURN_IMAGE_MAX_PX_CAP: u64 = 8192;

/// 是否请求回图：新开关 return_image 与旧开关 include_image（只在有它的工具
pub(super) fn wants_return_image(args: &Value) -> bool {
    optional_bool(args, "return_image").unwrap_or(false)
        || optional_bool(args, "include_image").unwrap_or(false)
}

/// 校验并解析显式传来的 max_px：负数/小数由 optional_count 报
pub(super) fn explicit_max_px(args: &Value) -> Result<Option<u64>> {
    Ok(optional_count(args, "max_px")?.map(|value| value.clamp(1, RETURN_IMAGE_MAX_PX_CAP)))
}

/// 把 RGBA8 按长边上限编码成 PNG：已在限内直接编码原图，超限先双线性缩小。
pub(super) fn encode_image_capped(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_px: u64,
) -> Option<(Vec<u8>, u32, u32, bool)> {
    let cap = max_px as f64;
    if f64::from(width) <= cap && f64::from(height) <= cap {
        return yanshi_render::png::encode_png(width, height, rgba)
            .map(|png| (png, width, height, false));
    }
    let ratio = cap / f64::from(width.max(height));
    let scaled_w = ((f64::from(width) * ratio).round().max(1.0)) as u32;
    let scaled_h = ((f64::from(height) * ratio).round().max(1.0)) as u32;
    let small = yanshi_core::resample::resample_rgba(
        rgba,
        width,
        height,
        scaled_w,
        scaled_h,
        yanshi_core::resample::ResampleFilter::Bilinear,
    )?;
    yanshi_render::png::encode_png(scaled_w, scaled_h, &small)
        .map(|png| (png, scaled_w, scaled_h, true))
}

/// 把 region 渲染成内嵌图附到回执上（smart 工具的统一回图路）。
pub(super) fn attach_region_return_image(
    ctx: &mut ToolContext<'_>,
    value: &mut Value,
    region: Bbox,
    max_px: u64,
) {
    let preview = match ctx.workspace.render_region(&ctx.doc_id, region) {
        Ok(preview) => preview,
        Err(error) => {
            value["image_omitted"] = json!(true);
            value["image_omitted_reason"] = json!(format!("成像区域渲染失败，未回图：{error}"));
            return;
        }
    };
    let encoded = match preview.rgba8.as_deref() {
        Some(rgba) => encode_image_capped(rgba, preview.width, preview.height, max_px),
        None => ctx
            .workspace
            .render_region_raw_active(&ctx.doc_id, region, None)
            .ok()
            .and_then(|(width, height, rgba)| encode_image_capped(&rgba, width, height, max_px)),
    };
    match encoded {
        Some((png, width, height, scaled)) => {
            value["image"] = json!({
                "mime_type": "image/png",
                "data": crate::base64::encode(&png),
                "width": width,
                "height": height,
            });
            value["image_region"] = json!(preview.bbox);
            if scaled {
                value["scaled_from"] = json!([preview.width, preview.height]);
                value["scaled_note"] = json!(format!(
                    "原区域 {}×{} 超过 max_px={}，已自动缩小到 {}×{} 内嵌；要看原尺寸请传 max_px={}",
                    preview.width,
                    preview.height,
                    max_px,
                    width,
                    height,
                    preview.width.max(preview.height)
                ));
            }
        }
        None => {
            value["image_omitted"] = json!(true);
            value["image_omitted_reason"] = json!(format!(
                "区域 {}×{} 的回图缩放或编码失败，未内嵌 base64（避免超大响应）；请改用 render_region 或 export_png 取图",
                preview.width, preview.height
            ));
        }
    }
}

/// smart 工具名（注册表里 smart_ 前缀的 9 只；fit_background_field 不带此前缀，
fn is_smart_tool(name: &str) -> bool {
    matches!(
        name,
        "smart_fill"
            | "smart_blend"
            | "smart_glaze"
            | "smart_edge_soften"
            | "smart_texture"
            | "smart_select"
            | "smart_sample"
            | "smart_erase_shape"
            | "smart_hatch_follow"
    )
}

/// 由参数推导 smart 工具的成像区域（画布坐标）：
fn smart_return_region(
    ctx: &mut ToolContext<'_>,
    tool: &str,
    args: &Value,
    value: &Value,
) -> Option<Bbox> {
    let points_bbox = |points: &Vec<Value>| -> Option<Bbox> {
        let mut x0 = f64::MAX;
        let mut y0 = f64::MAX;
        let mut x1 = f64::MIN;
        let mut y1 = f64::MIN;
        for point in points {
            let xy: Vec<f64> = point.as_array()?.iter().filter_map(Value::as_f64).collect();
            if xy.len() < 2 {
                continue;
            }
            x0 = x0.min(xy[0]);
            y0 = y0.min(xy[1]);
            x1 = x1.max(xy[0]);
            y1 = y1.max(xy[1]);
        }
        if x0 == f64::MAX {
            None
        } else {
            Some(Bbox::new(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0)))
        }
    };
    if tool == "smart_hatch_follow" {
        if let Some(guides) = args.get("guides").and_then(Value::as_array) {
            let mut all: Vec<Value> = Vec::new();
            for line in guides {
                if let Some(points) = line.as_array() {
                    all.extend(points.iter().cloned());
                }
            }
            if let Some(region) = points_bbox(&all) {
                return Some(region);
            }
        }
    }
    if let Some(shape) = args.get("shape") {
        if let Ok(parsed) = parse_smart_shape(shape, tool) {
            let (x0, y0, x1, y1) = parsed.bbox;
            if tool == "smart_erase_shape" && optional_bool(args, "invert").unwrap_or(false) {
                if let Some(document) = ctx.workspace.document(&ctx.doc_id) {
                    let state = document.state();
                    return Some(Bbox::new(0.0, 0.0, state.width as f64, state.height as f64));
                }
            }
            let mut region = Bbox::new(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0));
            if tool == "smart_erase_shape" {
                let feather = args
                    .get("feather")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0)
                    .max(0.0);
                region = Bbox::new(
                    region.x - feather,
                    region.y - feather,
                    region.w + 2.0 * feather,
                    region.h + 2.0 * feather,
                );
            }
            return Some(region);
        }
    }
    if let Some(guides) = args.get("guides").and_then(Value::as_array) {
        let mut all: Vec<Value> = Vec::new();
        for line in guides {
            if let Some(points) = line.as_array() {
                all.extend(points.iter().cloned());
            }
        }
        if let Some(region) = points_bbox(&all) {
            return Some(region);
        }
    }
    if let Some(points) = args.get("edge_path").and_then(Value::as_array) {
        if let Some(mut region) = points_bbox(points) {
            let pad = args
                .get("soften_width")
                .and_then(Value::as_f64)
                .unwrap_or(20.0)
                .max(0.0);
            region = Bbox::new(
                region.x - pad,
                region.y - pad,
                region.w + 2.0 * pad,
                region.h + 2.0 * pad,
            );
            return Some(region);
        }
    }
    if let Some(bbox) = value.get("bbox") {
        if let Ok(region) = parse_bbox(bbox) {
            if !region.is_empty() {
                return Some(region);
            }
        }
    }
    None
}

/// 校验 `data.color` / `data.stroke_color`（统一由 `yanshi_render` 解析）。
fn normalize_shape_bbox(data: &mut Value) {
    if let Some(geometry) = data.get_mut("geometry").and_then(Value::as_object_mut) {
        let flat = ["x", "y", "w", "h"]
            .iter()
            .all(|key| geometry.get(*key).and_then(Value::as_f64).is_some());
        if flat && geometry.get("bbox").is_none() {
            let number = |key: &str| geometry.get(key).and_then(Value::as_f64).unwrap_or(0.0);
            geometry.insert(
                "bbox".to_owned(),
                json!({"x": number("x"), "y": number("y"), "w": number("w"), "h": number("h")}),
            );
        }
    }
    if let Some(geometry) = data.get_mut("geometry").and_then(Value::as_object_mut) {
        if geometry.get("kind").and_then(Value::as_str) == Some("path")
            && geometry.get("subpaths").is_none()
        {
            if let Some(d) = geometry.get("d").and_then(Value::as_str).map(str::to_owned) {
                if let Ok(subpaths) = parse_svg_d(&d) {
                    geometry.insert("subpaths".to_owned(), subpaths);
                    geometry.remove("d");
                }
            }
        }
    }
    if let Some(geometry) = data.get_mut("geometry").and_then(Value::as_object_mut) {
        if geometry.get("kind").and_then(Value::as_str) == Some("path")
            && geometry.get("bbox").is_none()
        {
            let snapshot = Value::Object(geometry.clone());
            if let Ok(parsed) = yanshi_render::object::parse_path_subpaths(&snapshot) {
                if let Some((x, y, w, h)) =
                    yanshi_render::object::path_control_bbox(&parsed.subpaths)
                {
                    geometry.insert("bbox".to_owned(), json!({"x": x, "y": y, "w": w, "h": h}));
                }
            }
        }
    }
    let Some(geometry) = data.get_mut("geometry").and_then(Value::as_object_mut) else {
        return;
    };
    let Some(values) = geometry.get("bbox").and_then(Value::as_array).cloned() else {
        return;
    };
    if values.len() < 4 {
        return;
    }
    let number = |index: usize| values.get(index).and_then(Value::as_f64).unwrap_or(0.0);
    geometry.insert(
        "bbox".to_owned(),
        json!({"x": number(0), "y": number(1), "w": number(2), "h": number(3)}),
    );
}

/// **校验形状几何** ✓ —— 拒绝解析不了的写法 ✓，而不是静默落一个空对象 ✗。
fn validate_shape_geometry(data: &Value) -> Result<()> {
    let geometry = data.get("geometry").ok_or_else(|| {
        err_detail!(InvalidArgument, "形状缺少 geometry ✓：应形如 {\"kind\":\"rect\",\"bbox\":{\"x\":0,\"y\":0,\"w\":40,\"h\":30}}")
    })?;
    let geometry = geometry.as_object().ok_or_else(|| {
        err_detail!(InvalidArgument, "geometry 必须是对象 ✓（含 kind 与其尺寸字段）")
    })?;
    let kind = geometry
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            err_detail!(InvalidArgument, "geometry 缺少 kind ✓：可用 rect / ellipse / polygon / path")
        })?;
    match kind {
        "rect" | "ellipse" => {
            let bbox = geometry.get("bbox").and_then(|bbox| {
                if let Some(values) = bbox.as_array() {
                    Some((
                        values.first()?.as_f64()?,
                        values.get(1)?.as_f64()?,
                        values.get(2)?.as_f64()?,
                        values.get(3)?.as_f64()?,
                    ))
                } else {
                    let object = bbox.as_object()?;
                    let pick = |long: &str, short: &str| {
                        object
                            .get(long)
                            .or_else(|| object.get(short))
                            .and_then(Value::as_f64)
                    };
                    Some((
                        pick("x", "x")?,
                        pick("y", "y")?,
                        pick("width", "w")?,
                        pick("height", "h")?,
                    ))
                }
            });
            let Some((_, _, w, h)) = bbox else {
                return Err(err_detail!(InvalidArgument, format!("{kind} 形状需要 geometry.bbox ✓，形如 {{\"x\":0,\"y\":0,\"w\":40,\"h\":30}} 或 [0,0,40,30]")));
            };
            if !(w > 0.0 && h > 0.0) {
                return Err(err_detail!(InvalidArgument, format!("{kind} 形状的 bbox 宽高必须大于 0 ✓（实测 w={w}、h={h}）")));
            }
        }
        "polygon" => {
            let count = geometry
                .get("points")
                .and_then(Value::as_array)
                .map(|points| points.len())
                .unwrap_or(0);
            if count < 3 {
                return Err(err_detail!(InvalidArgument, format!("{kind} 形状需要 geometry.points ✓（至少 3 个 [x,y] 点，实测 {count} 个）")));
            }
        }
        "path" => {
            if let Some(d_value) = geometry.get("d") {
                if geometry.get("subpaths").is_some() {
                    return Err(err_detail!(InvalidArgument, "path 几何的 d 与 subpaths 只能给一个（二选一）".to_owned()));
                }
                let Some(d_str) = d_value.as_str() else {
                    return Err(err_detail!(InvalidArgument, "path 几何的 d 必须是字符串".to_owned()));
                };
                let subpaths = parse_svg_d(d_str).map_err(|reason| {
                    err_detail!(InvalidArgument, format!("path 几何非法：{reason}"))
                })?;
                let mut synthesized = serde_json::Map::new();
                synthesized.insert("subpaths".to_owned(), subpaths);
                if let Some(rule) = geometry.get("fill_rule") {
                    synthesized.insert("fill_rule".to_owned(), rule.clone());
                }
                if let Err(reason) =
                    yanshi_render::object::parse_path_subpaths(&Value::Object(synthesized))
                {
                    return Err(err_detail!(InvalidArgument, format!("path 几何非法：{reason}")));
                }
                return Ok(());
            }
            let geometry_value = Value::Object(geometry.clone());
            if let Err(reason) = yanshi_render::object::parse_path_subpaths(&geometry_value) {
                return Err(err_detail!(InvalidArgument, format!("path 几何非法：{reason}")));
            }
        }
        other => {
            return Err(err_detail!(InvalidArgument, format!("未知的形状 kind：{other} ✓（可用 rect / ellipse / polygon / path）")));
        }
    }
    Ok(())
}

fn validate_colors(data: &Value) -> Result<()> {
    for key in ["color", "stroke_color", "fill_color", "background_color"] {
        if let Some(value) = data.get(key) {
            if value.is_null() {
                continue;
            }
            if let Some(message) = yanshi_render::color::color_error(value) {
                return Err(err_detail!(InvalidArgument, format!("data.{key} {message}")));
            }
        }
    }
    Ok(())
}

fn missing(key: &str) -> YanshiError {
    err_detail!(InvalidArgument, format!("缺少必填参数 {key}"))
}

/// `brush_stroke` 缺 `layer_id` 时的报错：在原句后附当前文档的存活图层 id 列表
fn missing_layer_id_with_layers(ctx: &mut ToolContext<'_>, error: YanshiError) -> YanshiError {
    let Some(detail) = error.context.detail.clone() else {
        return error;
    };
    if detail != "缺少必填参数 layer_id" {
        return error;
    }
    let Ok(state) = document_state(ctx) else {
        return error;
    };
    let existing: Vec<String> = state
        .alive_layers()
        .iter()
        .map(|layer| layer.id.clone())
        .collect();
    let mut error = error;
    error.context.detail = Some(if existing.is_empty() {
        format!("{detail} ⇒ 现有图层：（一个都没有）")
    } else {
        format!("{detail} ⇒ 现有图层：{}", existing.join(", "))
    });
    error
}

/// 解析 `draw_text` 的 `data.position`：数组 `[x,y]` 与字典 `{x,y}` 都认。
fn parse_position(value: &Value) -> (f64, f64) {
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
}

fn parse_bbox(value: &Value) -> Result<Bbox> {
    if let Some(bbox) = Bbox::from_value(value) {
        return Ok(bbox);
    }
    if let Some(array) = value.as_array() {
        if array.len() == 4 {
            let numbers: Vec<f64> = array.iter().filter_map(Value::as_f64).collect();
            if numbers.len() == 4 {
                return Ok(Bbox::new(numbers[0], numbers[1], numbers[2], numbers[3]));
            }
        }
    }
    Err(err_detail!(InvalidArgument, "region 必须是 {x,y,w,h} 或 [x,y,w,h]"))
}

fn document_state(ctx: &mut ToolContext<'_>) -> Result<DocumentState> {
    ctx.workspace
        .document_mut(&ctx.doc_id)
        .map(|document| document.state().clone())
}

/// 保守白名单：该原子确定不会改像素（第 240 轮，详见实现笔记）。
fn atom_cannot_change_pixels(kind: yanshi_core::atom::AtomKind) -> bool {
    use yanshi_core::atom::AtomKind;
    matches!(
        kind,
        AtomKind::CreateLayer | AtomKind::CreateCheckpoint | AtomKind::Comment | AtomKind::Suggest
    )
}

/// 提交后的收尾：按 `wait_for_render` 决定是否等待渲染完成，并给出预览。
fn finish_mutation(
    ctx: &mut ToolContext<'_>,
    result: &CommitResult,
    preview_region: Option<Bbox>,
) -> Result<Value> {
    let metadata_only = ctx
        .workspace
        .document(&ctx.doc_id)
        .and_then(|document| {
            document
                .log()
                .get(result.atom_id.as_str())
                .map(|atom| atom.kind)
        })
        .map(atom_cannot_change_pixels)
        .unwrap_or(false);
    let preview_region = if metadata_only { None } else { preview_region };
    let caller_render_wanted = preview_region.is_some() && (!ctx.silent || result.job_id.is_some());
    let mut preview = None;
    let mut caller_render_done = false;
    if ctx.wait_for_render && caller_render_wanted {
        if let Some(bbox) = preview_region {
            let preview_started = std::time::Instant::now();
            let document = ctx.workspace.document_mut(&ctx.doc_id)?;
            let (width, height) = (document.state().width, document.state().height);
            let x = bbox.x.max(0.0).min((width as f64 - 1.0).max(0.0));
            let y = bbox.y.max(0.0).min((height as f64 - 1.0).max(0.0));
            let w = bbox.w.max(1.0).min(width as f64 - x);
            let h = bbox.h.max(1.0).min(height as f64 - y);
            let region = Bbox::new(x, y, w.max(1.0), h.max(1.0));
            if ctx.preview && !ctx.silent {
                let rendered = ctx.workspace.render_region_preview(&ctx.doc_id, region)?;
                ctx.time(Phase::Preview, preview_started);
                caller_render_done = true;
                preview = Some(PreviewInfo::Fresh(Box::new(rendered)));
            } else {
                ctx.workspace
                    .render_region_complete_jobs(&ctx.doc_id, region)?;
                ctx.time(Phase::Preview, preview_started);
                caller_render_done = true;
            }
        }
    }

    let mut job_status = None;
    if let Some(job_id) = &result.job_id {
        if ctx.wait_for_render {
            if caller_render_done {
                let document = ctx.workspace.document_mut(&ctx.doc_id)?;
                let job = document.jobs_mut().get(job_id, ctx.now)?;
                job_status = Some(job.status.as_str().to_owned());
            } else {
                let preview_started = std::time::Instant::now();
                let document = ctx.workspace.document_mut(&ctx.doc_id)?;
                let _ = document.run_pending_jobs()?;
                let job = document.jobs_mut().get(job_id, ctx.now)?;
                job_status = Some(job.status.as_str().to_owned());
                let _ = ctx.workspace.cache_document_preview(&ctx.doc_id);
                ctx.time(Phase::Preview, preview_started);
            }
        } else {
            job_status = Some(JobStatus::Submitted.as_str().to_owned());
        }
    }

    if ctx.wait_for_render && !ctx.silent && preview.is_none() && preview_region.is_none() {
        let document = ctx.workspace.document_mut(&ctx.doc_id)?;
        if let Some(url) = document.latest_preview_url() {
            preview = Some(PreviewInfo::Cached(url));
        }
    }
    if ctx.preview && ctx.wait_for_render && !ctx.silent && preview.is_none() {
        let size = DocThumbSize::S256;
        let preview_started = std::time::Instant::now();
        if let Some(url) = ctx.workspace.ensure_document_thumbnail(&ctx.doc_id, size)? {
            preview = Some(PreviewInfo::Cached(url));
        }
        ctx.time(Phase::Preview, preview_started);
    }
    Ok(commit_response(
        result,
        preview.as_ref(),
        job_status.as_deref(),
        Vec::new(),
    ))
}

fn region_of(result: &CommitResult) -> Option<Bbox> {
    result
        .dirty_bbox
        .map(|b| Bbox::new(b[0], b[1], b[2].max(1.0), b[3].max(1.0)))
}
/// **所有工具实现的公共包装** ✓（外部测试报告 P2）。
fn dispatch(spec: &ToolSpec, ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let started = std::time::Instant::now();
    let base = ctx.timings;
    let smart_max_px = if is_smart_tool(spec.name)
        && (wants_return_image(args) || args.get("max_px").is_some_and(|value| !value.is_null()))
    {
        Some(explicit_max_px(args)?.unwrap_or(RETURN_IMAGE_DEFAULT_MAX_PX))
    } else {
        None
    };
    let wants_smart_image = is_smart_tool(spec.name) && wants_return_image(args);
    let mut outcome = dispatch_inner(spec, ctx, args);
    if wants_smart_image {
        if let Ok(value) = &mut outcome {
            match smart_return_region(ctx, spec.name, args, value) {
                Some(region) => attach_region_return_image(
                    ctx,
                    value,
                    region,
                    smart_max_px.unwrap_or(RETURN_IMAGE_DEFAULT_MAX_PX),
                ),
                None => {
                    value["image_omitted"] = json!(true);
                    value["image_omitted_reason"] = json!(
                        "无法从本次调用参数推导成像区域（没有形状、引导线、边缘路径或选区包围盒），故未回图"
                    );
                }
            }
        }
    }
    let delta = ctx.timings.since(&base);
    match outcome {
        Ok(mut value) => {
            attach_timings(&mut value, &delta.report(started.elapsed()));
            attach_ms_per_stroke_avg(&mut value, spec.name);
            Ok(value)
        }
        Err(error) => Err(error),
    }
}

fn dispatch_inner(spec: &ToolSpec, ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    if let Some(error) = vector_layer_tool_guard(spec.name, ctx, args) {
        return Err(error);
    }
    match spec.name {
        "sample_color" => read_sample_color(ctx, args),
        "sample_colors" => read_sample_colors(ctx, args),
        "get_histogram" => read_get_histogram(ctx, args),
        "get_document" => read_get_document(ctx, args),
        "reference_trace_region" => read_reference_trace_region(ctx, args),
        "set_anchor" => write_set_anchor(ctx, args),
        "get_anchors" => read_get_anchors(ctx, args),
        "delete_anchor" => write_delete_anchor(ctx, args),
        "calibrate" => write_calibrate(ctx, args),
        "get_state" => read_get_state(ctx, args),
        "list_documents" => read_list_documents(ctx),
        "memory_status" => read_memory_status(ctx),
        "list_layers" => read_list_layers(ctx),
        "describe_canvas" => read_describe_canvas(ctx),
        "explain_tool" => read_explain_tool(ctx, args),
        "yanshi_help" => read_yanshi_help(ctx, args),
        "list_objects" => read_list_objects(ctx, args),
        "get_object" => read_get_object(ctx, args),
        "get_path" => read_get_path(ctx, args),
        "edit_path" => write_edit_path(ctx, args),
        "render_region" => read_render_region(ctx, args),
        "collect_garbage" => read_collect_garbage(ctx, args),
        "create_layer" => write_create_layer(ctx, args),
        "update_layer" => write_update_layer(ctx, args),
        "delete_layer" => write_delete_layer(ctx, args),
        "reorder_layers" => write_reorder_layers(ctx, args),
        "reorder_objects" => write_reorder_objects(ctx, args),
        "duplicate_layer" => write_duplicate_layer(ctx, args),
        "put_blob" => write_put_blob(ctx, args),
        "import_image" => write_import_image(ctx, args),
        "draw_stroke" => write_draw(ctx, args, AtomKind::DrawStroke),
        "draw_shape" => write_draw(ctx, args, AtomKind::DrawShape),
        "fill_region" => write_fill_region(ctx, args),
        "draw_text" => {
            let family = args
                .get("data")
                .and_then(|data| data.get("font"))
                .and_then(Value::as_str)
                .unwrap_or("builtin")
                .to_owned();
            if family.is_empty() || family == "builtin" {
                write_draw(ctx, args, AtomKind::DrawText)
            } else {
                write_draw_text_with_font(ctx, args, &family)
            }
        }
        "list_fonts" => read_list_fonts(ctx, args),
        "fill" => write_draw(ctx, args, AtomKind::Fill),
        "erase" => write_draw(ctx, args, AtomKind::Erase),
        "update_object" => write_update_object(ctx, args),
        "replace_object_data" => write_replace_object_data(ctx, args),
        "update_stroke" => write_update_stroke(ctx, args),
        "create_instance" => write_create_instance(ctx, args),
        "convert_to_shape" => write_convert_to_shape(ctx, args),
        "convert_to_path" => write_convert_to_path(ctx, args),
        "transform_object" => write_transform_object(ctx, args),
        "restore_object" => write_restore_object(ctx, args),
        "get_object_history" => read_get_object_history(ctx, args),
        "find_atom" => read_find_atom(ctx, args),
        "get_stroke_log" => read_get_stroke_log(ctx, args),
        "get_diff" => read_get_diff(ctx, args),
        "get_ancestors" => read_get_ancestors(ctx, args),
        "get_descendants" => read_get_descendants(ctx, args),
        "submit_offline" => write_submit_offline(ctx, args),
        "blob_gc" => write_blob_gc(ctx, args),
        "list_stashes" => read_list_stashes(ctx, args),
        "apply_stash" => write_apply_stash(ctx, args),
        "discard_stash" => write_discard_stash(ctx, args),
        "import_psd" => write_import_psd(ctx, args),
        "import_psd_layers" => write_import_psd_layers(ctx, args),
        "export_psd_layers" => write_export_psd_layers(ctx, args),
        "resample" => write_resample(ctx, args),
        "resolve_conflict" => write_resolve_conflict(ctx, args),
        "begin_transaction" => write_begin_transaction(ctx, args),
        "commit_transaction" => write_commit_transaction(ctx, args),
        "begin_changeset" => write_begin_changeset(ctx, args),
        "commit_changeset" => write_commit_changeset(ctx, args),
        "abort_changeset" => write_abort_changeset(ctx, args),
        "get_changesets" => read_get_changesets(ctx, args),
        "revert_changeset" => write_revert_changeset(ctx, args),
        "path_edit" => write_path_edit(ctx, args),
        "get_dependency_graph" => read_get_dependency_graph(ctx, args),
        "update_sync_policy" => write_update_sync_policy(ctx, args),
        "update_override" => write_update_override(ctx, args),
        "detach_instance" => write_detach_instance(ctx, args),
        "link_to_master" => write_link_to_master(ctx, args),
        "get_resolved_state" => read_get_resolved_state(ctx, args),
        "create_group" => write_create_group(ctx, args),
        "add_to_group" => write_add_to_group(ctx, args),
        "remove_from_group" => write_remove_from_group(ctx, args),
        "set_group_transform" => write_set_group_transform(ctx, args),
        "move_object" => write_move_object(ctx, args),
        "resize_canvas_bounds" => write_resize_canvas_bounds(ctx, args),
        "scale_canvas" => write_scale_canvas(ctx, args),
        "rotate_canvas" => write_rotate_canvas(ctx, args),
        "flip_canvas" => write_flip_canvas(ctx, args),
        "crop_canvas" => write_crop_canvas(ctx, args),
        "extend_canvas" => write_extend_canvas(ctx, args),
        "vector_erase" => write_vector_erase(ctx, args),
        "vector_hit_test" => read_vector_hit_test(ctx, args),
        "delete_object" => write_tombstone(ctx, args, "object_id"),
        "revert_group" => write_revert_group(ctx, args),
        "revert_to_seq" => write_revert_to_seq(ctx, args),
        "revert_atoms" => write_revert_atoms(ctx, args),
        "revert" => write_history_atom(ctx, args, AtomKind::Revert, "atom_id"),
        "undo_last" => write_undo_last(ctx, args),
        "get_undo_status" => read_get_undo_status(ctx, args),
        "redo_last" => write_redo_last(ctx, args),
        "reapply" => write_history_atom(ctx, args, AtomKind::Reapply, "atom_id"),
        "get_log" => read_get_log(ctx, args),
        "get_preferences" => read_get_preferences(ctx, args),
        "set_reference" => write_set_reference(ctx, args),
        "clear_reference" => write_clear_reference(ctx, args),
        "set_preferences" => write_set_preferences(ctx, args),
        "get_job" => read_get_job(ctx, args),
        "get_render_status" => read_get_render_status(ctx, args),
        "cancel_job" => write_cancel_job(ctx, args),
        "get_inflight" => read_get_inflight(ctx, args),
        "cancel_operation" => write_cancel_operation(ctx, args),
        "batch" => write_batch(ctx, args),
        "checkpoint" => write_checkpoint(ctx, args),
        "get_checkpoints" => read_get_checkpoints(ctx),
        "declare_head" => write_declare_head(ctx, args),
        "revert_to" => write_revert_to(ctx, args),
        "restore_checkpoint" => write_restore_checkpoint(ctx, args),
        "create_annotation" => write_create_annotation(ctx, args),
        "update_annotation" => write_update_annotation(ctx, args),
        "delete_annotation" => write_delete_annotation(ctx, args),
        "list_annotations" => read_list_annotations(ctx, args),
        "get_annotation" => read_get_annotation(ctx, args),
        "resolve_annotation" => write_resolve_annotation(ctx, args, AnnotationStatus::Resolved),
        "reject_annotation" => write_resolve_annotation(ctx, args, AnnotationStatus::Rejected),
        "add_adjustment" => write_add_effect(ctx, args, EffectKind::Adjustment),
        "apply_adjustments" => write_apply_adjustments(ctx, args),
        "add_filter" => write_add_effect(ctx, args, EffectKind::Filter),
        "update_adjustment" => write_update_effect(ctx, args, EffectKind::Adjustment),
        "update_filter" => write_update_effect(ctx, args, EffectKind::Filter),
        "list_effects" => read_list_effects(ctx, args),
        "list_presets" => read_list_presets(ctx, args),
        "get_preset" => read_get_preset(ctx, args),
        "apply_preset" => write_apply_preset(ctx, args),
        "preview_preset" => read_preview_preset(ctx, args),
        "create_mask" => write_create_mask(ctx, args),
        "paint_mask" => write_paint_mask(ctx, args),
        "delete_mask" => write_delete_mask(ctx, args),
        "create_range_mask" => write_create_range_mask(ctx, args),
        "create_selection" => write_create_selection(ctx, args),
        "delete_selection" => write_delete_selection(ctx, args),
        "list_selections" => read_list_selections(ctx),
        "clone_stamp" => write_retouch(ctx, args, "clone_stamp"),
        "heal_stamp" => write_retouch(ctx, args, "heal"),
        "smudge" => write_retouch(ctx, args, "smudge"),
        "patch" => write_patch(ctx, args),
        "estimate_dehaze" => read_estimate_dehaze(ctx),
        "frequency_separation" => write_frequency_separation(ctx, args),
        "dodge_burn_setup" => write_dodge_burn_setup(ctx, args),
        "auto_retouch" => write_auto_retouch(ctx, args),
        "liquify_push" => write_liquify(ctx, args, "push"),
        "liquify_twirl" => write_liquify(ctx, args, "twirl"),
        "liquify_pinch" => write_liquify(ctx, args, "pinch"),
        "comment" => write_comment(ctx, args),
        "suggest" => write_suggest(ctx, args),
        "preview_suggestion" => read_preview_suggestion(ctx, args),
        "accept_suggestion" => write_accept_suggestion(ctx, args),
        "accept_suggestions" => write_accept_suggestions(ctx, args),
        "reject_suggestion" => write_reject_suggestion(ctx, args),
        "reject_suggestions" => write_reject_suggestions(ctx, args),
        "new_document" => write_new_document(ctx, args),
        "medium_stroke" => write_medium_stroke(ctx, args),
        "export_project" => write_export_project(ctx, args),
        "verify_package" => write_verify_package(ctx, args),
        "list_textures" => write_list_textures(ctx, args),
        "list_assets" => write_list_assets(ctx, args),
        "brush_stroke" => write_brush_stroke(ctx, args),
        "stroke_path" => write_stroke_path(ctx, args),
        "combine_shapes" => write_combine_shapes(ctx, args),
        "smart_fill" => write_smart_fill(ctx, args),
        "smart_blend" => write_smart_blend(ctx, args),
        "smart_glaze" => write_smart_glaze(ctx, args),
        "smart_edge_soften" => write_smart_edge_soften(ctx, args),
        "smart_texture" => write_smart_texture(ctx, args),
        "smart_select" => write_smart_select(ctx, args),
        "smart_sample" => write_smart_sample(ctx, args),
        "smart_erase_shape" => write_smart_erase_shape(ctx, args),
        "smart_hatch_follow" => write_smart_hatch_follow(ctx, args),
        "transform_selection" => write_transform_selection(ctx, args),
        "select_opaque_pixels" => write_select_opaque_pixels(ctx, args),
        "brush_preview" => write_brush_preview(ctx, args),
        "swatch_brush_strokes" => write_swatch_brush_strokes(ctx, args),
        "save_palette" => write_save_palette(ctx, args),
        "list_palette_colors" => write_list_palette_colors(ctx, args),
        "analyze_region" => read_analyze_region(ctx, args),
        "stroke_heatmap" => read_stroke_heatmap(ctx, args),
        "texture_background" => write_texture_background(ctx, args),
        "rebackground" => write_rebackground(ctx, args),
        "bake_layer" => write_bake_layer(ctx, args),
        "bake_document" => write_bake_document(ctx, args),
        "recover_baked_blobs" => write_recover_baked_blobs(ctx, args),
        "get_bake_status" => read_get_bake_status(ctx, args),
        "toned_ground" => write_toned_ground(ctx, args),
        "gradient_fill" => write_gradient_fill(ctx, args),
        "gradient_blend" => write_gradient_blend(ctx, args),
        "scatter_strokes" => write_scatter_strokes(ctx, args),
        "import_project" => write_import_project(ctx, args),
        "delete_document" => write_delete_document(ctx, args),
        "release_document" => write_release_document(ctx, args),
        "reopen_document" => write_reopen_document(ctx, args),
        "revoke_token" => write_revoke_token(ctx, args),
        "import_asset" => write_import_asset(ctx, args),
        "export_png" => write_export_png(ctx, args),
        "export_svg" => write_export_svg(ctx, args),
        "fit_background_field" => write_fit_background_field(ctx, args),
        "export_book_pngs" => write_export_book_pngs(ctx, args),
        "export_timelapse" => write_export_timelapse(ctx, args),
        "try_stroke" => write_try_stroke(ctx, args),
        "try_batch" => write_try_batch(ctx, args),
        "commit_batch" => write_commit_batch(ctx, args),
        "commit_stroke" => write_commit_stroke(ctx, args),
        "discard_stroke" => write_discard_stroke(ctx, args),
        "list_attempts" => read_list_attempts(ctx, args),
        "list_atoms" => read_list_atoms(ctx, args),
        "get_atom" => read_get_atom(ctx, args),
        "list_comments" => read_list_comments(ctx, args),
        "list_suggestions" => read_list_suggestions(ctx, args),
        "set_property" => write_set_property(ctx, args),
        "set_layer_blend" => write_set_layer_blend(ctx, args),
        "list_engine_capabilities" => read_list_engine_capabilities(ctx, args),
        "get_brush_settings" => read_get_brush_settings(ctx, args),
        "set_brush_setting" => write_set_brush_setting(ctx, args),
        "set_brush_dynamics" => write_set_brush_dynamics(ctx, args),
        "get_brush_dynamics" => read_get_brush_dynamics(ctx, args),
        "set_brush_curve" => write_set_brush_curve(ctx, args),
        "apply_curve_preset" => write_apply_curve_preset(ctx, args),
        "lock_layer" => write_lock_layer(ctx, args, true),
        "unlock_layer" => write_lock_layer(ctx, args, false),
        "list_brushes" => read_list_brushes(ctx, args),
        "collect_diagnostics" => read_collect_diagnostics(ctx, args),
        other => Err(err_detail!(InvalidArgument, format!("工具 {other} 尚未实现"))),
    }
}

/// **读取画布某一点的颜色** ✓（第 856 轮 ✓，只读 ✓）。
fn read_sample_colors(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let raw_points = args
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            err_detail!(InvalidArgument, "缺少 points ⇒ 形如 [[120,64], [200,80]]（画布坐标，像素）")
        })?;
    let mut points: Vec<(f64, f64)> = Vec::with_capacity(raw_points.len());
    for (index, point) in raw_points.iter().enumerate() {
        let pair = point.as_array().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("points[{index}] 应为 [x,y]，实际 {point}"))
        })?;
        let x = pair.first().and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("points[{index}][0] 不是数字"))
        })?;
        let y = pair.get(1).and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("points[{index}][1] 不是数字"))
        })?;
        points.push((x, y));
    }
    if points.is_empty() {
        return Err(err_detail!(InvalidArgument, "points 不能为空"));
    }
    let (mut ax, mut ay) = (f64::INFINITY, f64::INFINITY);
    let (mut bx, mut by) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (x, y) in &points {
        ax = ax.min(*x);
        ay = ay.min(*y);
        bx = bx.max(*x);
        by = by.max(*y);
    }
    let (canvas_w, canvas_h) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| {
            (
                document.state().width as f64,
                document.state().height as f64,
            )
        })
        .unwrap_or((0.0, 0.0));
    let x0 = ax.floor().max(0.0);
    let y0 = ay.floor().max(0.0);
    let w = ((bx.floor() - x0) + 1.0)
        .max(1.0)
        .min((canvas_w - x0).max(1.0));
    let h = ((by.floor() - y0) + 1.0)
        .max(1.0)
        .min((canvas_h - y0).max(1.0));
    let region = Bbox::new(x0, y0, w, h);
    ctx.count_region_render();
    let render_started = std::time::Instant::now();
    let (_, _, raw) = ctx.workspace.render_region_raw(&ctx.doc_id, region)?;
    ctx.time(Phase::Render, render_started);
    let stride = (w as usize) * 4;
    let mut samples = Vec::with_capacity(points.len());
    let mut outside_count = 0usize;
    for (index, (x, y)) in points.iter().enumerate() {
        let outside = *x < 0.0 || *y < 0.0 || *x >= canvas_w || *y >= canvas_h;
        let rgba = if outside {
            outside_count += 1;
            Value::Null
        } else {
            let px = ((x.floor() as i64) - (x0 as i64)).max(0) as usize;
            let py = ((y.floor() as i64) - (y0 as i64)).max(0) as usize;
            let offset = py * stride + px * 4;
            match raw.get(offset..offset + 4) {
                Some(chunk) => json!([chunk[0], chunk[1], chunk[2], chunk[3]]),
                None => Value::Null,
            }
        };
        samples.push(json!({"index": index, "x": x, "y": y, "rgba": rgba, "outside": outside}));
    }
    let warnings = if outside_count > 0 {
        vec![format!(
            "{outside_count} 个点在画布**外面** ⇒ 它们的 rgba 是 null ✓（画布 {canvas_w}×{canvas_h}，\
             原点在**左上角** ✓）。这不是「画布边缘的颜色」✗ —— 那会让人以为取色成功 ✓。"
        )]
    } else {
        Vec::new()
    };
    Ok(json!({
        "ok": true,
        "count": samples.len(),
        "outside_count": outside_count,
        "warnings": warnings,
        "region": {"x": x0, "y": y0, "w": w, "h": h},
        "samples": samples,
    }))
}

fn read_sample_color(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let number = |key: &str| -> Result<f64> {
        args.get(key).and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("缺少 {key}（画布坐标，像素 ⇒ 例如 {{\"x\": 120, \"y\": 64}}）"))
        })
    };
    let (x, y) = (number("x")?, number("y")?);
    let region = Bbox::new(x, y, 1.0, 1.0);
    let rendered = ctx.workspace.render_region(&ctx.doc_id, region)?;
    let (_, _, raw) = ctx.workspace.render_region_raw(&ctx.doc_id, region)?;
    let rgba = match raw.first_chunk::<4>() {
        Some(chunk) => json!([chunk[0], chunk[1], chunk[2], chunk[3]]),
        None => Value::Null,
    };
    Ok(json!({
        "ok": true,
        "x": x,
        "y": y,
        "rgba": rgba,
        "bbox": rendered.bbox,
        "width": rendered.width,
        "height": rendered.height,
        "mime_type": rendered.mime_type,
        "blob_hash": rendered.blob_hash.to_string(),
    }))
}

/// 取一个必需的数值参数（缺/类型不对都报清楚 ✓）。
fn require_f64(args: &Value, key: &str) -> Result<f64> {
    args.get(key).and_then(Value::as_f64).ok_or_else(|| {
        err_detail!(InvalidArgument, format!("{key} 必须是数值"))
    })
}

/// **★ 命名锚点：写一个（真机报告 2026-10-15）★** —— 同名覆盖 ✓。
fn write_set_anchor(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let name = require_str(args, "name")?;
    if name.is_empty() {
        return Err(err_detail!(InvalidArgument, "name 不能为空"));
    }
    let x = require_f64(args, "x")?;
    let y = require_f64(args, "y")?;
    let mut payload = json!({"name": name, "x": x, "y": y});
    if let Some(note) = optional_str(args, "note") {
        payload["note"] = json!(note);
    }
    let result = ctx.commit(AtomKind::SetAnchor, payload)?;
    finish_mutation(ctx, &result, None)
}

/// **★ 命名锚点：删一个 ★**（不存在则 `precondition` 已经会拒 ✓）。
fn write_delete_anchor(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let name = require_str(args, "name")?;
    {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        if !document.state().anchors.contains_key(&name) {
            return Err(err_detail!(InvalidArgument, format!("找不到锚点 {name} ⇒ 现有锚点：{}", document .state() .anchors .keys() .cloned() .collect::<Vec<_>>() .join(", "))));
        }
    }
    let result = ctx.commit(AtomKind::DeleteAnchor, json!({ "name": name }))?;
    finish_mutation(ctx, &result, None)
}

/// **★ 坐标校准（Muse 建议 2，P1）★** —— 画标记、渲染、**在像素里量回来** ✓。
fn write_calibrate(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let (width, height) = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        (
            document.state().width as f64,
            document.state().height as f64,
        )
    };
    if width <= 0.0 || height <= 0.0 {
        return Err(err_detail!(InvalidArgument, "画布尺寸为 0 ⇒ 先建文档"));
    }
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(16.0)
        .clamp(4.0, 96.0);
    let tolerance = args
        .get("tolerance")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .max(0.0);
    let cleanup = args.get("cleanup").and_then(Value::as_bool).unwrap_or(true);
    let inset = size * 2.0;
    let expected: Vec<(f64, f64)> = match args.get("points").and_then(Value::as_array) {
        Some(items) if !items.is_empty() => items
            .iter()
            .filter_map(|item| {
                let pair = item.as_array()?;
                Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
            })
            .collect(),
        _ => vec![
            (inset, inset),
            (width - inset, inset),
            (width / 2.0, height / 2.0),
            (inset, height - inset),
            (width - inset, height - inset),
        ],
    };
    if expected.is_empty() {
        return Err(err_detail!(InvalidArgument, "points 解析后为空 ⇒ 每项要是 [x, y]"));
    }
    let layer_id = match optional_str(args, "layer_id") {
        Some(explicit) => explicit,
        None => {
            let seq = ctx
                .workspace
                .document(&ctx.doc_id)
                .map(|document| document.state().head_seq)
                .unwrap_or(0);
            format!("__calibration_{seq}")
        }
    };
    let seq_before = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.state().head_seq)
        .unwrap_or(0);
    ctx.commit(
        AtomKind::CreateLayer,
        json!({"layer_id": layer_id, "name": "__calibration"}),
    )?;
    for (index, (x, y)) in expected.iter().enumerate() {
        ctx.commit(
            AtomKind::DrawShape,
            json!({
                "layer_id": layer_id,
                "object_id": format!("{layer_id}_{index}"),
                "data": {
                    "geometry": {
                        "kind": "rect",
                        "bbox": {"x": x - size / 2.0, "y": y - size / 2.0, "w": size, "h": size},
                    },
                    "color": {"r": 255, "g": 0, "b": 255, "a": 255},
                },
            }),
        )?;
    }
    let region = Bbox::new(0.0, 0.0, width, height);
    let (_, _, raw) = ctx.workspace.render_region_raw(&ctx.doc_id, region)?;
    let stride = width.max(1.0) as usize;
    let mut marks: Vec<Value> = Vec::new();
    let mut worst = 0.0f64;
    for (x, y) in &expected {
        let radius = size * 2.0;
        let x0 = ((x - radius).floor().max(0.0)) as usize;
        let x1 = ((x + radius).ceil().min(width)) as usize;
        let y0 = ((y - radius).floor().max(0.0)) as usize;
        let y1 = ((y + radius).ceil().min(height)) as usize;
        let (mut sum_x, mut sum_y, mut pixels) = (0.0f64, 0.0f64, 0u32);
        for py in y0..y1 {
            for px in x0..x1 {
                let at = (py * stride + px) * 4;
                if at + 2 >= raw.len() {
                    continue;
                }
                if raw[at] > 160 && raw[at + 1] < 96 && raw[at + 2] > 160 {
                    sum_x += px as f64 + 0.5;
                    sum_y += py as f64 + 0.5;
                    pixels += 1;
                }
            }
        }
        let actual = if pixels > 0 {
            Some((sum_x / f64::from(pixels), sum_y / f64::from(pixels)))
        } else {
            None
        };
        let (dx, dy, ok) = match actual {
            Some((ax, ay)) => {
                let dx = ax - x;
                let dy = ay - y;
                let ok = dx.abs() <= tolerance && dy.abs() <= tolerance;
                if dx.abs().max(dy.abs()) > worst {
                    worst = dx.abs().max(dy.abs());
                }
                (Some(dx), Some(dy), ok)
            }
            None => (None, None, false),
        };
        marks.push(json!({
            "expected": {"x": x, "y": y},
            "actual": actual.map(|(ax, ay)| json!({"x": ax, "y": ay})),
            "dx": dx,
            "dy": dy,
            "pixels": pixels,
            "ok": ok,
        }));
    }
    let passed = marks
        .iter()
        .all(|mark| mark.get("ok").and_then(Value::as_bool) == Some(true));
    let mut undone = 0u64;
    if cleanup {
        let targets: Vec<String> = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| {
                document
                    .log()
                    .iter()
                    .filter(|atom| atom.seq > seq_before)
                    .map(|atom| atom.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for atom_id in targets.iter().rev() {
            let undone_result = write_history_atom(
                ctx,
                &json!({ "atom_id": atom_id }),
                AtomKind::Revert,
                "atom_id",
            )?;
            if undone_result.get("ok").and_then(Value::as_bool) == Some(true) {
                undone += 1;
            }
        }
    }
    Ok(json!({
        "ok": true,
        "canvas": {"width": width, "height": height},
        "size": size,
        "tolerance": tolerance,
        "marks": marks,
        "max_deviation": worst,
        "passed": passed,
        "layer_id": layer_id,
        "cleanup": {"requested": cleanup, "undone": undone},
        "note": "偏差在 tolerance 内 ⇒ 这条链（写原子→折叠→栅格化→取像素）没有引入偏移 ✓；                 超出 ⇒ 先看 marks 里哪个点偏、偏多少 ✓（这就是排查的起点 ✓）。                 校准通过而画面仍错位 ⇒ 问题在调用方的坐标估算上 ✓。",
    }))
}

/// **★ 命名锚点：读全部 ★** —— 从**文档状态**读 ✓（所以跨会话、跨重启都在 ✓）。
fn read_get_anchors(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let anchors = document.state().anchors.clone();
    Ok(json!({
        "ok": true,
        "anchors": anchors,
        "count": anchors.len(),
    }))
}

fn read_get_document(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let mut summary = ctx.workspace.summary_json(&ctx.doc_id)?;
    let explicitly_asked_for_image = args.get("preview_size").is_some();
    let requested_preview = args
        .get("preview_size")
        .and_then(Value::as_f64)
        .filter(|value| *value > 0.0);
    let size = args
        .get("preview_size")
        .map(DocThumbSize::parse)
        .unwrap_or(DocThumbSize::S256);
    let needs_preview = !ctx.workspace.document_thumbnail_is_current(&ctx.doc_id);
    let already_deferred = ctx.workspace.mark_preview_deferred(&ctx.doc_id);
    let first_preview = needs_preview && !already_deferred;
    let preview_started = std::time::Instant::now();
    let mut preview_gen_ms: u64 = 0;
    let mut preview_state = ctx.workspace.preview_state(&ctx.doc_id, size)?;
    match &preview_state {
        crate::service::PreviewState::Ready(url) => {
            summary["thumb_url"] = json!(url);
            summary["thumb_size"] = json!(size.kind().size());
        }
        crate::service::PreviewState::Pending => {
            if already_deferred || explicitly_asked_for_image {
                let preview_started = std::time::Instant::now();
                if let Some(url) = ctx.workspace.ensure_document_thumbnail(&ctx.doc_id, size)? {
                    summary["thumb_url"] = json!(url);
                    summary["thumb_size"] = json!(size.kind().size());
                    preview_state = crate::service::PreviewState::Ready(url);
                }
                preview_gen_ms = preview_started
                    .elapsed()
                    .as_secs_f64()
                    .mul_add(1000.0, 0.0)
                    .round() as u64;
            }
        }
        crate::service::PreviewState::Unavailable => {}
    }
    ctx.time(Phase::Preview, preview_started);
    summary["preview_size"] = json!(size.kind().size());
    summary["first_preview"] = json!(first_preview);
    summary["preview_state"] = json!(match &preview_state {
        crate::service::PreviewState::Ready(_) => "ready",
        crate::service::PreviewState::Pending => "pending",
        crate::service::PreviewState::Unavailable => "unavailable",
    });
    summary["first_preview_ms"] = json!(preview_gen_ms);
    if let Some(document) = ctx.workspace.document(&ctx.doc_id) {
        let (renders, full_canvas) = document.preview_render_counts();
        summary["preview_renders"] = json!(renders);
        summary["full_canvas_renders"] = json!(full_canvas);
        summary["thumbnail_renders"] = json!(document.thumbnail_render_count());
        summary["open_ms"] = json!(document.open_ms());
        let cache = document.cache_stats();
        summary["cache_evictions"] = json!(cache.evictions);
        summary["cache_used_bytes"] = json!(cache.used_bytes);
    }
    if let Some(requested) = requested_preview {
        let effective = summary
            .get("thumb_size")
            .and_then(Value::as_u64)
            .map(|value| value as f64)
            .unwrap_or(0.0);
        if effective > 0.0 {
            summary["preview_size_requested"] = json!(requested);
            summary["preview_size_effective"] = json!(effective);
            if requested > effective {
                summary["preview_size_capped"] = json!(true);
                let text = format!(
                    "preview_size 要了 {requested}px，而缩略图目前只有 64/128/256 三档 ⇒ 本次**实际给的是 {effective}px** \
                     （**这不是静默夹**：这两个字段就是让你看见 ✓）。要更高分辨率的局部预览请用 `render_region`（可 `max_px`）✓，\
                     整幅导出请用 `export_png` ✓"
                );
                match summary.get_mut("warnings").and_then(Value::as_array_mut) {
                    Some(list) => list.push(json!(text)),
                    None => summary["warnings"] = json!([text]),
                }
            }
        }
    }
    summary["session_doc_id"] = json!(ctx.doc_id.clone());
    let documents_started = std::time::Instant::now();
    let documents_result = documents_summary_json(ctx.workspace);
    ctx.time(Phase::Fold, documents_started);
    if let Ok(documents) = documents_result {
        summary["documents_count"] = json!(documents.len());
        summary["documents"] = json!(documents);
    }
    Ok(summary)
}

fn read_get_state(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let include_objects = optional_bool(args, "include_objects").unwrap_or(false);
    let include_hidden = optional_bool(args, "include_hidden").unwrap_or(false);
    let state = document_state(ctx)?;
    let layers: Vec<Value> = state
        .alive_layers()
        .into_iter()
        .filter(|layer| include_hidden || layer.visible)
        .map(|layer| {
            json!({
                "layer_id": layer.id,
                "name": layer.name,
                "type": layer.layer_type,
                "z_index": layer.z_index,
                "visible": layer.visible,
                "opacity": layer.opacity,
                "blend_mode": layer.blend_mode,
                "locked": layer.locked,
                "mask_id": layer.mask_id,
            })
        })
        .collect();
    let mut value = json!({
        "doc_id": ctx.doc_id,
        "head_seq": state.head_seq,
        "width": state.width,
        "height": state.height,
        "color_space": state.color_space,
        "layers": layers,
        "checkpoints": state.checkpoints.len(),
    });
    if include_objects {
        value["objects"] = json!(state
            .alive_objects()
            .into_iter()
            .filter(|object| include_hidden || object.visible)
            .map(summary_object)
            .collect::<Vec<_>>());
    }
    let size = args
        .get("preview_size")
        .map(DocThumbSize::parse)
        .unwrap_or(DocThumbSize::S256);
    let preview_started = std::time::Instant::now();
    if let Some(url) = ctx.workspace.ensure_document_thumbnail(&ctx.doc_id, size)? {
        value["thumb_url"] = json!(url);
    }
    ctx.time(Phase::Preview, preview_started);
    Ok(value)
}

/// 校验并规范化 `data.medium` ✓（设计 11.1 的插件介质描述符）。
fn validate_medium(data: &Value) -> Result<()> {
    let Some(medium) = data.get("medium") else {
        return Ok(());
    };
    let object = medium.as_object().ok_or_else(|| {
        err_detail!(InvalidArgument, "medium 必须是对象，形如 {\"id\": \"oil\", \"version\": 1}")
    })?;
    let id = object.get("id").and_then(Value::as_str).unwrap_or_default();
    if id.is_empty() {
        return Err(err_detail!(InvalidArgument, "medium.id 不能为空"));
    }
    if !id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-')
    {
        return Err(err_detail!(InvalidArgument, format!("medium.id 只允许字母、数字、点、下划线与连字符，得到 {id}")));
    }
    match object.get("version").and_then(Value::as_u64) {
        Some(version) if version >= 1 => {}
        _ => {
            return Err(err_detail!(InvalidArgument, "medium.version 必须是 ≥1 的整数"))
        }
    }
    Ok(())
}

/// 从对象 `data` 里取出介质描述符（供 `list_objects`/`get_object` 与查看器显示 ✓）。
fn medium_of(object: &yanshi_core::Object) -> Option<Value> {
    object.data.get("medium").cloned()
}

fn summary_object(object: &yanshi_core::Object) -> Value {
    json!({
        "object_id": object.id,
        "layer_id": object.layer_id,
        "type": object.object_type,
        "z_index": object.z_index,
        "visible": object.visible,
        "enabled": object.enabled,
        "locked": object.locked,
        "current_version": object.current_version,
        "versions": object.versions.len(),
        "bbox": yanshi_render::object_bbox(object).map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]),
        "medium": medium_of(object),
    })
}

/// `list_documents` 的条目口径：`list_documents` 与 `get_document` 的磁盘清单
fn documents_summary_json(workspace: &Workspace) -> Result<Vec<Value>> {
    Ok(workspace
        .list_documents()?
        .into_iter()
        .map(|summary| {
            json!({
                "doc_id": summary.doc_id,
                "width": summary.width,
                "height": summary.height,
                "layers": summary.layers,
                "objects": summary.objects,
            })
        })
        .collect())
}

/// **列出工作区里的文档** ✓（第三方 MCP 实测报告 P0-2 ✓）。
fn read_list_documents(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let started = std::time::Instant::now();
    let documents = documents_summary_json(ctx.workspace);
    ctx.time(Phase::Fold, started);
    let documents = documents?;
    Ok(json!({ "documents": documents, "count": documents.len() }))
}

/// **会话内存观测** ✓（#11 路线 B）：进程内全部已载入文档的量度之和
fn read_memory_status(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let status = ctx.workspace.session_memory_status();
    Ok(json!({ "memory_status": status }))
}

/// 给错工具名时列出最接近的 3 个候选（`explain_tool`、`yanshi_help` 与 HTTP 工具详情共用，
pub fn nearest_tool_names(name: &str) -> Vec<&'static str> {
    let specs = tools_registry::ALL_TOOLS;
    let lowered = name.to_lowercase();
    let mut near: Vec<&'static str> = specs
        .iter()
        .map(|spec| spec.name)
        .filter(|candidate| {
            candidate.contains(lowered.as_str())
                || lowered.contains(*candidate)
                || candidate
                    .split('_')
                    .any(|part| !part.is_empty() && lowered.contains(part))
        })
        .take(3)
        .collect();
    if near.is_empty() {
        near = specs.iter().map(|spec| spec.name).take(3).collect();
    }
    near
}

/// **`explain_tool`** ✓ —— 把**一个工具**的签名吐出来（第 1557 轮；外部 `B10` 的建议）
fn read_explain_tool(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let _ = ctx; // 只读：不需要画布状态
    let name = match args.get("name").and_then(Value::as_str) {
        Some(name) => name.to_string(),
        None => match args.get("tool").and_then(Value::as_str) {
            Some(tool) => tool.to_string(),
            None => {
                return Err(err_detail!(InvalidArgument, "缺少 name（要查的工具名，如 `stroke_path`；也接受 `tool` 这个写法）" .to_string()));
            }
        },
    };
    let name = name.as_str();
    let specs = tools_registry::ALL_TOOLS;
    let Some(spec) = specs.iter().find(|spec| spec.name == name) else {
        let near = nearest_tool_names(name);
        return Err(err_detail!(ReferenceNotFound, format!("没有工具叫 `{name}` ⇒ 最接近的候选：{} ⇒ **要看全部**用 `GET /api/tools`（HTTP）或 `tools/list`（MCP）的精简清单；要某工具的完整参数面与示例 ⇒ `yanshi_help` 或 `GET /api/tools/{{name}}`", near.join("／"))));
    };
    let required: Vec<&str> = spec
        .params
        .iter()
        .filter(|param| param.required)
        .map(|param| param.name)
        .collect();
    let optional: Vec<&str> = spec
        .params
        .iter()
        .filter(|param| !param.required)
        .map(|param| param.name)
        .collect();
    Ok(json!({
        "ok": true,
        "name": spec.name,
        "profile": format!("{:?}", spec.profile).to_lowercase(),
        "mutating": spec.mutating,
        "summary": spec.summary,
        "required": required,
        "optional": optional,
        "params": spec.params.iter().map(|param| json!({
            "name": param.name,
            "type": format!("{:?}", param.kind),
            "required": param.required,
            "doc": param.description,
        })).collect::<Vec<_>>(),
        "example": tools_examples::TOOL_EXAMPLES
            .iter()
            .find(|(tool, _)| *tool == spec.name)
            .map(|(_, example)| *example)
            .unwrap_or(""),
        "returns_hint": "返回字段没有一份权威表（**别信猜的** ✗）：\
                         实际返回用一次真调用看（响应里的键就是全部），\
                         或读 `docs/design/tool-examples.md` 里同一个工具的示例",
        "how_to_call": if required.is_empty() {
            "这个工具**没有必填参数** ⇒ 只给 optional 里的键即可".to_owned()
        } else {
            format!(
                "**必填**：{}（缺了会明确报错）⇒ 其余键都在 optional 里，按需给",
                required.join("、")
            )
        },
    }))
}

/// **`yanshi_help`** —— 两级帮助的第二级（director-desk 的 `director_help` 同款语义）。
fn read_yanshi_help(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let _ = ctx; // 只读：不需要画布状态；查的是注册表（ALL_TOOLS，与 explain_tool 同口径）
    let names = args.get("names").filter(|value| !value.is_null());
    let topic = args.get("topic").and_then(Value::as_str);
    let full = args.get("full").and_then(Value::as_bool).unwrap_or(true);
    match (names, topic) {
        (Some(_), Some(_)) => Err(err_detail!(InvalidArgument, "`names` 与 `topic` 二选一：要么查 1–3 个工具的完整契约（`names`），要么取一组工具的指引（`topic`）" .to_string())),
        (None, None) => Err(err_detail!(InvalidArgument, "缺少 `names` 或 `topic`：`names: [\"brush_stroke\"]` 查完整契约，`topic: \"core\"` 取一组工具的指引（core／history／changeset／retouch／conflict／annotation／collab／structure／photo）" .to_string())),
        (Some(names), None) => {
            let list = names.as_array().ok_or_else(|| {
                err_detail!(InvalidArgument, "`names` 必须是工具名数组，如 `[\"brush_stroke\"]`".to_string())
            })?;
            if list.is_empty() || list.len() > 3 {
                return Err(err_detail!(InvalidArgument, format!("`names` 只能 1–3 个工具，得到 {} 个", list.len())));
            }
            let mut tools = Vec::new();
            for name in list {
                let name = name.as_str().ok_or_else(|| {
                    err_detail!(InvalidArgument, "`names` 里的每一项都必须是工具名字符串".to_string())
                })?;
                let Some(spec) = tools_registry::ALL_TOOLS
                    .iter()
                    .find(|spec| spec.name == name)
                else {
                    let near = nearest_tool_names(name);
                    return Err(err_detail!(ReferenceNotFound, format!("没有工具叫 `{name}` ⇒ 最接近的候选：{} ⇒ **要看全部**用 `GET /api/tools`（HTTP）或 `tools/list`（MCP）的精简清单", near.join("／"))));
                };
                if full {
                    tools.push(tool_full_value(name).expect("刚查到在注册表里"));
                } else {
                    tools.push(slim_tool_value(spec));
                }
            }
            Ok(json!({ "ok": true, "tools": tools }))
        }
        (None, Some(topic)) => {
            if args.get("full").filter(|value| !value.is_null()).is_some() {
                return Err(err_detail!(InvalidArgument, "`full` 只与 `names` 联用：`topic` 模式下不要给 `full`".to_string()));
            }
            topic_help(topic)
        }
    }
}

/// `yanshi_help` 的 `topic` 模式：返回该组的指引。
fn topic_help(topic: &str) -> Result<Value> {
    const TOPICS: &str =
        "core／history／changeset／retouch／conflict／annotation／collab／structure／photo";
    let (intro, tools): (&str, Vec<&ToolSpec>) = match topic {
        "core" => (
            "核心层：默认注册的工具。",
            tools_registry::ALL_TOOLS
                .iter()
                .filter(|tool| tool.profile == Profile::Core)
                .collect(),
        ),
        "history" => (
            "历史与检查点。",
            tools_registry::ALL_TOOLS
                .iter()
                .filter(|tool| tool.profile == Profile::History)
                .collect(),
        ),
        "changeset" => (
            "变更集与事务。",
            tools_registry::ALL_TOOLS
                .iter()
                .filter(|tool| tool.profile == Profile::Changeset)
                .collect(),
        ),
        "retouch" => (
            "修图。",
            tools_registry::ALL_TOOLS
                .iter()
                .filter(|tool| tool.profile == Profile::Retouch)
                .collect(),
        ),
        "conflict" => (
            "冲突解决。",
            tools_registry::ALL_TOOLS
                .iter()
                .filter(|tool| tool.profile == Profile::Conflict)
                .collect(),
        ),
        "annotation" => (
            "标注。",
            tools_registry::ALL_TOOLS
                .iter()
                .filter(|tool| tool.profile == Profile::Annotation)
                .collect(),
        ),
        "collab" => (
            "协作评论与建议。",
            tools_registry::ALL_TOOLS
                .iter()
                .filter(|tool| tool.profile == Profile::Collab)
                .collect(),
        ),
        "structure" => (
            "结构修改（属性、路径、笔刷）。",
            tools_registry::ALL_TOOLS
                .iter()
                .filter(|tool| tool.profile == Profile::Structure)
                .collect(),
        ),
        "photo" => (
            "照片修复/精修预设包含的工具（白名单）。",
            tools_registry::PHOTO_TOOLS
                .iter()
                .filter_map(|name| {
                    tools_registry::ALL_TOOLS
                        .iter()
                        .find(|tool| tool.name == *name)
                })
                .collect(),
        ),
        _ => {
            return Err(err_detail!(InvalidArgument, format!("未知 topic `{topic}` ⇒ 可用的 topic：{TOPICS}")));
        }
    };
    Ok(json!({
        "ok": true,
        "topic": topic,
        "guide": format!(
            "【{topic}】{intro}共 {} 个工具。每个工具只给一句话摘要；\
             要某工具的完整参数面与示例，用 `yanshi_help` 的 `names` 或 HTTP `GET /api/tools/{{name}}`。\
             当前会话实际启用的组以 `tools/list` 的 `profiles` 字段为准。",
            tools.len()
        ),
        "tools": tools
            .iter()
            .map(|tool| json!({
                "name": tool.name,
                "summary": short_summary(tool.name).unwrap_or(tool.summary),
            }))
            .collect::<Vec<_>>(),
    }))
}

/// `describe_canvas` 的 `estimated_memory_bytes` 估计器（报告 5/6 分诊第 1 项）。
fn estimate_memory_bytes(
    rss_mb: Option<u64>,
    rss_per_atom: u64,
    atom_total: usize,
    alive_objects: usize,
) -> u64 {
    if rss_per_atom > 0 {
        return rss_per_atom.saturating_mul(atom_total as u64);
    }
    if let Some(mb) = rss_mb {
        return mb.saturating_mul(1_024 * 1_024);
    }
    (alive_objects as u64).saturating_mul(180)
}

fn read_describe_canvas(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let (width, height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
        .unwrap_or((0, 0));
    let state = document_state(ctx)?;
    let mut masks: Vec<Value> = state
        .masks
        .values()
        .map(|mask| {
            json!({
                "mask_id": mask.id,
                "mode": mask.mode,
                "feather": mask.feather,
                "shape": mask.shape,
            })
        })
        .collect();
    masks.sort_by(|a, b| {
        a.get("mask_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .cmp(b.get("mask_id").and_then(Value::as_str).unwrap_or(""))
    });
    let mut selections: Vec<Value> = state
        .selections
        .values()
        .filter(|selection| !selection.is_deleted())
        .map(|selection| {
            json!({
                "selection_id": selection.id,
                "mode": selection.mode,
                "feather": selection.feather,
                "invert": selection.invert,
                "shape": selection.shape,
            })
        })
        .collect();
    selections.sort_by(|a, b| {
        a.get("selection_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .cmp(b.get("selection_id").and_then(Value::as_str).unwrap_or(""))
    });
    let atom_total = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.log().len())
        .unwrap_or(0);
    let rss_mb = proc_rss_mb();
    const MIN_ATOMS_FOR_AVERAGE: usize = 100;
    let rss_per_atom = match (rss_mb, atom_total) {
        (Some(mb), n) if n >= MIN_ATOMS_FOR_AVERAGE => (mb * 1_024 * 1_024) / n as u64,
        _ => 0,
    };
    let estimated_memory_bytes = estimate_memory_bytes(
        rss_mb,
        rss_per_atom,
        atom_total,
        state.alive_objects().len(),
    );
    Ok(json!({
        "ok": true,
        "width": width,
        "height": height,
        "layers": state.alive_layers().into_iter().map(|layer| json!({
            "layer_id": layer.id,
            "name": layer.name,
            "type": layer.layer_type,
            "kind": layer.layer_type,
            "visible": layer.visible,
            "opacity": layer.opacity,
            "blend_mode": layer.blend_mode,
            "locked": layer.locked,
            "mask_id": layer.mask_id,
            "objects": state.objects_in_layer(&layer.id).len(),
        })).collect::<Vec<_>>(),
        "selections": selections,
        "masks": masks,
        "estimated_memory_bytes": estimated_memory_bytes,
        "server_rss_mb": rss_mb,
        "bytes_per_atom_avg": rss_per_atom,
        "counts": {
            "layers": state.alive_layers().len(),
            "selections": selections.len(),
            "masks": masks.len(),
            "atoms": atom_total,
        },
    }))
}

/// **本进程的 RSS（MB）** ✓ —— 读 `/proc/self/status` 的 `VmRSS`（Linux）。
fn proc_rss_mb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb / 1_024);
        }
    }
    None
}

/// **本机可用内存（MB）** ✓ —— 读 `/proc/meminfo` 的 `MemAvailable`（Linux）。
fn proc_mem_available_mb() -> Option<u64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemAvailable:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb / 1_024);
        }
    }
    None
}

fn read_list_layers(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let state = document_state(ctx)?;
    Ok(json!({
        "layers": state.alive_layers().into_iter().map(|layer| json!({
            "layer_id": layer.id,
            "name": layer.name,
            "metadata": layer.metadata,
            "type": layer.layer_type,
            "kind": layer.layer_type,
            "parent_id": layer.parent_id,
            "z_index": layer.z_index,
            "visible": layer.visible,
            "opacity": layer.opacity,
            "blend_mode": layer.blend_mode,
            "locked": layer.locked,
            "alpha_lock": layer.alpha_lock,
            "clipping_mask": layer.clipping_mask,
            "mask_id": layer.mask_id,
            "objects": state.objects_in_layer(&layer.id).len(),
        })).collect::<Vec<_>>(),
        "count": state.alive_layers().len(),
    }))
}

fn read_list_objects(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_filter = optional_str(args, "layer_id");
    let type_filter = optional_str(args, "type");
    let include_hidden = optional_bool(args, "include_hidden").unwrap_or(false);
    let state = document_state(ctx)?;
    let objects: Vec<Value> = state
        .alive_objects()
        .into_iter()
        .filter(|object| {
            layer_filter
                .as_deref()
                .is_none_or(|id| object.layer_id == id)
        })
        .filter(|object| {
            type_filter
                .as_deref()
                .is_none_or(|kind| object_type_name(object.object_type) == kind)
        })
        .filter(|object| include_hidden || object.visible)
        .map(summary_object)
        .collect();
    Ok(json!({"objects": objects, "count": objects.len()}))
}

fn read_get_object(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let include_history = optional_bool(args, "include_history").unwrap_or(false);
    let state = document_state(ctx)?;
    let object = state.objects.get(&object_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在"))
        .with_object(object_id.clone())
    })?;
    let mut value = summary_object(object);
    value["data"] = object.data.clone();
    value["transform"] =
        json!({"matrix": object.transform.matrix, "pivot": object.transform.pivot});
    value["created_by"] = json!(object.created_by);
    value["deleted_by"] = json!(object.deleted_by);
    value["blobs"] = json!(object
        .blobs
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>());
    if include_history {
        value["version_chain"] = json!(object.versions);
    }
    Ok(value)
}

/// 孤儿 GC：默认只报告（干跑），`confirm: true` 才删除。
fn read_collect_garbage(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let confirm = args
        .get("confirm")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let now = ctx.now;
    let ttl = args
        .get("ttl_seconds")
        .and_then(Value::as_i64)
        .map(|value| value.max(0))
        .unwrap_or_else(|| ctx.workspace.settings().orphan_ttl_seconds);
    let (report, plan) = if confirm {
        let (report, plan) = ctx.workspace.collect_garbage_with_ttl(now, ttl)?;
        (Some(report), plan)
    } else {
        (None, ctx.workspace.plan_garbage_with_ttl(now, ttl)?)
    };

    let expiring_bytes: u64 = plan.expiring.iter().map(|entry| entry.size).sum();
    let orphan_bytes: u64 = plan.orphans.iter().map(|entry| entry.size).sum();
    let historical_bytes: u64 = plan.historical.iter().map(|entry| entry.size).sum();

    let mut response = json!({
        "dry_run": !confirm,
        "ttl_seconds": ttl,
        "scanned": plan.active.len() + plan.historical.len() + plan.orphans.len(),
        "active": plan.active.len(),
        "historical": plan.historical.len(),
        "historical_bytes": historical_bytes,
        "orphans": plan.orphans.len(),
        "orphan_bytes": orphan_bytes,
        "expiring": plan.expiring.len(),
        "expiring_bytes": expiring_bytes,
        "reclaimed_blobs": 0,
        "reclaimed_bytes": 0,
        "note": if confirm {
            "已回收超过 TTL 的孤儿；日志与 Manifest 引用的 blob 不会被删除"
        } else {
            "干跑：未删除任何 blob；确认回收请传 confirm=true"
        },
    });

    if let Some(report) = report {
        response["reclaimed_blobs"] = json!(report.deleted.len());
        response["reclaimed_bytes"] = json!(report.bytes_reclaimed);
        response["scanned"] = json!(report.scanned);
        response["retained_active"] = json!(report.retained_active);
        response["retained_historical"] = json!(report.retained_historical);
    }
    Ok(response)
}

/// **★ `list_brushes`：真的列出可用笔刷（P1 #9 · 第 254 轮）★**
fn medium_brush_keywords(medium: &str) -> Option<&'static [&'static str]> {
    match medium {
        "oil" => Some(&[
            "oil-",
            "oil_",
            "flat",
            "mop",
            "knife",
            "smudge",
            "smear",
            "detail_brush",
            "imp_details",
            "classic-knife",
        ]),
        "watercolor" => Some(&[
            "watercolor",
            "water-",
            "water_",
            "wet_",
            "wet-",
            "thin_watercolor",
            "wateryflat",
            "acrylic",
        ]),
        "sketch" => Some(&["pencil", "2b", "4h", "8b", "charcoal", "sketch", "chalk"]),
        "ink" => Some(&[
            "calligraphy",
            "ink",
            "textured_ink",
            "sumi",
            "dip-pen",
            "brushpen",
            "kabura",
            "penbrush",
        ]),
        "pastel" => Some(&["pastel", "chalk", "smudge", "smear", "charcoal-blur"]),
        "marker" => Some(&["marker", "felt", "chisel", "brushpen"]),
        "pencil" => Some(&["pencil", "graphite", "charcoal", "crayon", "2b", "4h", "8b"]),
        "pixel" => Some(&["pixel", "block", "hard-edge", "square"]),
        _ => None,
    }
}

fn read_list_brushes(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let limit = optional_count(args, "limit")?;
    let offset = optional_count(args, "offset")?.unwrap_or(0) as usize;
    let filter = args
        .get("filter")
        .and_then(Value::as_str)
        .map(|value| value.to_lowercase());
    let medium_keywords = args
        .get("medium")
        .and_then(Value::as_str)
        .and_then(|m| medium_brush_keywords(&m.to_lowercase()));
    let entries = ctx.workspace.list_assets("brush").unwrap_or_default();
    let mut brushes: Vec<Value> = Vec::new();
    for entry in entries {
        let name = entry.name.clone();
        let name_lower = name.to_lowercase();
        if let Some(needle) = filter.as_ref() {
            if !name_lower.contains(needle.as_str()) {
                continue;
            }
        }
        if let Some(keywords) = medium_keywords {
            if !keywords.iter().any(|kw| name_lower.contains(kw)) {
                continue;
            }
        }
        let parsed = ctx
            .workspace
            .resolve_asset("brush", &name)
            .ok()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| hokusai::myb::from_str(&text).ok());
        match parsed {
            Some(brush) => {
                let (pressure_sensitive, pressure_settings) = brush_pressure_response(&brush);
                let smudge = f64::from(brush.get(hokusai::BrushSetting::Smudge).base_value);
                let mut entry = json!({
                    "name": name,
                    "reads_canvas": brush_reads_the_canvas(&brush),
                    "pressure_sensitive": pressure_sensitive,
                    "pressure_settings": pressure_settings,
                    "params": canonical_param_summary(&brush),
                    "smudge": smudge,
                });
                if smudge > 0.0 {
                    entry["smudge_note"] = json!("涂抹类：须先有颜料");
                }
                brushes.push(entry);
            }
            None => brushes.push(json!({
                "name": name,
                "params": null,
                "reads_canvas": null,
                "pressure_sensitive": null,
                "pressure_settings": null,
                "smudge": null,
                "note": "读不到或解析失败",
            })),
        }
    }
    brushes.sort_by(|a, b| {
        a.get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .cmp(b.get("name").and_then(Value::as_str).unwrap_or_default())
    });
    let total = brushes.len();
    let page: Vec<Value> = match limit {
        Some(max) => brushes
            .into_iter()
            .skip(offset)
            .take(max as usize)
            .collect(),
        None => brushes.into_iter().skip(offset).collect(),
    };
    let count = page.len();
    let end = offset.saturating_add(count);
    let has_more = end < total;
    let next_offset = if has_more { Some(end) } else { None };
    Ok(json!({
        "brushes": page,
        "count": count,
        "total": total,
        "offset": offset,
        "has_more": has_more,
        "next_offset": next_offset,
        "brushes_available": total > 0,
        "filter": filter,
        "canonical_param_names": hokusai::BrushSetting::ALL
            .iter()
            .map(|setting| setting.cname())
            .collect::<Vec<_>>(),
        "note": "列的是 assets/brushes 与工作区缓存里的 .myb（MyPaint 物理）。要覆盖其中任意字段 => 用 brush_stroke 的 brush_params{规范名: 数值}。内核自带的 4 支光栅笔刷（round/soft_round/jitter/dashed）不在这个列表里，它们用 draw_stroke。"
    }))
}

/// **`.myb` 参数摘要：只列与**出厂默认不同**的字段（第 254 轮）**
fn canonical_param_summary(brush: &hokusai::Brush) -> Value {
    let defaults = hokusai::Brush::new();
    let mut out = serde_json::Map::new();
    for setting in hokusai::BrushSetting::ALL {
        let value = brush.get(*setting).base_value;
        if value != defaults.get(*setting).base_value {
            out.insert(setting.cname().to_owned(), json!(value));
        }
    }
    Value::Object(out)
}

/// **采集诊断包** ✓（`collect_diagnostics` ✓）—— 采集实现见 `crate::diagnostics` ✓。
fn read_collect_diagnostics(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let mut limits = crate::diagnostics::Limits::default();
    if let Some(include) = optional_bool(args, "include_thumbnail") {
        limits.include_thumbnail = include;
    }
    if let Some(max_bytes) = optional_count(args, "max_bytes")? {
        if max_bytes < 64 * 1024 {
            return Err(err_detail!(InvalidArgument, "max_bytes 太小（至少 65536）⇒ 诊断包至少要装得下 README 与元数据"));
        }
        limits.max_archive_bytes = max_bytes as usize;
        limits.max_content_bytes = ((max_bytes as usize) / 4 * 3).max(32 * 1024);
    }
    let facts =
        ctx.diagnostics_facts()
            .cloned()
            .unwrap_or_else(|| crate::diagnostics::SurfaceFacts {
                surface: "tool".to_owned(),
                ..Default::default()
            });
    let request = crate::diagnostics::DiagnosticsRequest {
        doc_id: ctx.doc_id.clone(),
        facts,
        limits,
    };
    let bundle = crate::diagnostics::collect(ctx.workspace, &request)?;
    let zip = bundle.zip()?;
    let hash = yanshi_core::BlobHash::from_bytes(&zip);
    let mut value = json!({
        "doc_id": ctx.doc_id,
        "format": "zip (deflate)",
        "bytes": zip.len(),
        "content_bytes": bundle.content_bytes,
        "sha256": hash.as_str(),
        "entries": bundle.entry_names(),
        "entry_sizes": bundle.entry_sizes(),
        "notes": bundle.notes,
        "privacy": bundle.privacy,
        "max_archive_bytes": limits.max_archive_bytes,
        "not_captured": [
            "进程 fd 2 上第三方/panic 直接写出的原始字节（本 crate 禁止 unsafe，无法接管 stderr）",
            "已被 stderr 环形缓冲覆盖掉的更早行（只在 stderr.meta.json 里报数量）",
            "已被截断掉的更早原子（见 atoms.meta.json 的 total / first_included_seq）",
            "全量像素与全部 blob（需要时用 export_project 单独导出）",
        ],
        "hint": "archive_base64 就是 zip 的全部字节：base64 解码后另存为 .zip，任何 zip 读取器都能打开，包内先读 README.txt",
    });
    match optional_str(args, "path") {
        Some(raw) => {
            let path = guarded_output_path(&raw)?;
            std::fs::write(&path, &zip).map_err(|error| {
                err_detail!(InvalidArgument, format!("写诊断包失败：{} ⇒ {error}", path.display()))
            })?;
            value["archive_path"] = json!(path);
        }
        None => {
            value["archive_base64"] = json!(crate::base64::encode(&zip));
        }
    }
    Ok(value)
}

/// **单文档存活图层数上限** ✓（审计 M-6 ✓）。
const MAX_LAYERS_PER_DOC: usize = 256;

fn write_create_layer(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = optional_str(args, "layer_id")
        .unwrap_or_else(|| format!("layer_{}", yanshi_core::Ulid::new().encode()));
    let mut payload = json!({
        "layer_id": layer_id,
        "name": optional_str(args, "name").unwrap_or_else(|| {
            let tail = layer_id.get(layer_id.len().saturating_sub(4)..).unwrap_or("");
            if tail.is_empty() {
                "图层".to_string()
            } else {
                format!("图层 {tail}")
            }
        }),
    });
    let map_kind = |kind: &str| -> Result<&'static str> {
        match kind {
            "raster" => Ok("raster"),
            "vector" => Ok("vector"),
            other => Err(err_detail!(InvalidArgument, format!("kind=「{other}」不认识：只收 raster / vector（图层组与蒙版请用 type ✓）"))),
        }
    };
    let layer_type = match (optional_str(args, "kind"), optional_str(args, "type")) {
        (Some(kind), Some(explicit)) => {
            let mapped = map_kind(&kind)?;
            if mapped != explicit {
                return Err(err_detail!(InvalidArgument, format!("kind=「{kind}」与 type=「{explicit}」不一致 ⇒ 说清你要哪种图层")));
            }
            Some(mapped.to_owned())
        }
        (Some(kind), None) => Some(map_kind(&kind)?.to_owned()),
        (None, Some(explicit)) => {
            if !matches!(
                explicit.as_str(),
                "raster" | "vector" | "layer_group" | "mask"
            ) {
                return Err(err_detail!(InvalidArgument, format!("type=「{explicit}」不认识：只收 raster / vector / layer_group / mask")));
            }
            Some(explicit)
        }
        (None, None) => None,
    };
    if let Some(ref layer_type) = layer_type {
        payload["type"] = json!(layer_type);
    }
    if let Some(value) = optional_str(args, "parent_id") {
        payload["parent_id"] = json!(value);
    }
    if let Some(z_index) = args.get("z_index").and_then(Value::as_i64) {
        payload["z_index"] = json!(z_index);
    }
    if let Some(value) = args.get("metadata") {
        let object = value.as_object().ok_or_else(|| {
            err_detail!(InvalidArgument, "metadata 必须是对象（例如 {\"name_recipe\": {...}}）")
        })?;
        payload["metadata"] = Value::Object(object.clone());
    }
    let if_exists = optional_str(args, "if_exists").unwrap_or_default();
    if if_exists == "reuse" {
        let existing = ctx.workspace.document(&ctx.doc_id).and_then(|document| {
            let state = document.state();
            state
                .layers
                .get(&layer_id)
                .map(|layer| (layer.name.clone(), state.layer_alive(&layer_id)))
        });
        if let Some(name) = existing.filter(|(_, alive)| *alive).map(|(name, _)| name) {
            return Ok(json!({
                "ok": true,
                "reused": true,
                "layer_id": layer_id,
                "name": name,
                "detail": format!(
                    "图层 {layer_id} 已存在 ⇒ 按 if_exists=reuse **复用**它 ✓（没有新建、也没有报错 ✓）"
                ),
            }));
        }
    }
    let alive_layers = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| {
            let state = document.state();
            state
                .layers
                .values()
                .filter(|layer| !layer.is_deleted())
                .count()
        })
        .unwrap_or(0);
    if alive_layers >= MAX_LAYERS_PER_DOC {
        return Err(err_detail!(PreconditionFailed, format!("文档 {} 已有 {alive_layers} 个存活图层（上限 {MAX_LAYERS_PER_DOC}）⇒ 先删掉不用的图层再建 ✓", ctx.doc_id)));
    }
    let result = ctx.commit(AtomKind::CreateLayer, payload)?;
    let region = region_of(&result);
    let mut value = finish_mutation(ctx, &result, region)?;
    value["layer_id"] = json!(layer_id);
    value["layer_type"] = json!(layer_type.as_deref().unwrap_or("raster"));
    Ok(value)
}

const LAYER_PATCH_KEYS: [&str; 14] = [
    "name",
    "visible",
    "opacity",
    "blend_mode",
    "locked",
    "alpha_lock",
    "clipping_mask",
    "mask_id",
    META_AUTO_BAKE,
    META_ALLOW_AUTO_RASTERIZE,
    META_ALLOW_AUTO_CLIP,
    META_ALLOW_AUTO_FLATTEN,
    "z_index",
    "parent_id",
];

fn write_update_layer(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let patch = require_object(args, "patch")?.clone();
    let patch = patch.as_object().ok_or_else(|| missing("patch"))?;
    if let Some(value) = patch.get("blend_mode") {
        let name = value.as_str().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("blend_mode 必须是字符串 ⇒ 可用：{}", yanshi_render::blend::BlendMode::NAMES.join(" / ")))
        })?;
        if yanshi_render::blend::BlendMode::parse(name).is_none() {
            return Err(err_detail!(InvalidArgument, format!("不支持的混合模式 {name} ⇒ 可用：{}", yanshi_render::blend::BlendMode::NAMES.join(" / "))));
        }
    }
    if let Some(value) = patch.get("parent_id") {
        if !value.is_null() {
            let parent = value.as_str().ok_or_else(|| {
                err_detail!(InvalidArgument, "parent_id 必须是字符串（图层组 id）或 null（移出组）")
            })?;
            let state = document_state(ctx)?;
            let target = state
                .layers
                .get(parent)
                .filter(|l| !l.is_deleted())
                .ok_or_else(|| {
                    err_detail!(ReferenceNotFound, format!("父图层组 {parent} 不存在"))
                })?;
            if target.layer_type != yanshi_core::LayerType::LayerGroup {
                return Err(err_detail!(InvalidArgument, format!("{parent} 的类型是 {:?} ⇒ parent_id 只能指向 layer_group", target.layer_type)));
            }
            if parent == layer_id {
                return Err(err_detail!(InvalidArgument, "图层不能以自己为父"));
            }
            let mut cursor = target.parent_id.clone();
            let mut hops = 0;
            while let Some(up) = cursor {
                if up == layer_id {
                    return Err(err_detail!(InvalidArgument, format!("{parent} 已经在 {layer_id} 里面 ⇒ 会成环")));
                }
                hops += 1;
                if hops > 64 {
                    break;
                }
                cursor = state.layers.get(&up).and_then(|l| l.parent_id.clone());
            }
        }
    }
    if let Some(value) = patch.get("mask_id") {
        if !value.is_null() {
            guard_mask_link_not_flatten_baked(ctx, &layer_id)?;
        }
    }
    for key in [
        META_AUTO_BAKE,
        META_ALLOW_AUTO_RASTERIZE,
        META_ALLOW_AUTO_CLIP,
        META_ALLOW_AUTO_FLATTEN,
    ] {
        if let Some(value) = patch.get(key) {
            if value.as_bool().is_none() {
                return Err(err_detail!(InvalidArgument, format!("{key} 必须是布尔（auto-bake 层开关与预授权只接受 true/false）")));
            }
        }
    }
    let mut atoms = Vec::new();
    for key in LAYER_PATCH_KEYS {
        if let Some(value) = patch.get(key) {
            atoms.push(Atom::new(
                AtomKind::SetProperty,
                ctx.actor.clone(),
                ctx.session.clone(),
                json!({"layer_id": layer_id, "key": key, "value": value}),
            ));
        }
    }
    if atoms.is_empty() {
        return Err(err_detail!(InvalidArgument, "patch 中没有可修改的图层属性"));
    }
    let changeset = Changeset::new_id();
    let results = ctx.commit_changeset(atoms, changeset.clone())?;
    if [
        META_AUTO_BAKE,
        META_ALLOW_AUTO_RASTERIZE,
        META_ALLOW_AUTO_CLIP,
        META_ALLOW_AUTO_FLATTEN,
    ]
    .iter()
    .any(|key| patch.contains_key(*key))
    {
        clear_auto_bake_state_for_settings_change(ctx, &layer_id);
    }
    let responses: Vec<Value> = results
        .iter()
        .map(|result| commit_response(result, None, None, Vec::new()))
        .collect();
    Ok(json!({
        "changeset_id": changeset,
        "atoms": responses,
        "count": results.len(),
        "head": results.last().map(|result| result.head_seq),
    }))
}

fn write_delete_layer(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let result = ctx.commit(AtomKind::Tombstone, json!({ "layer_id": layer_id }))?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

/// **复制图层** ✓（用户点名的图层功能之一 ✓；后端此前**没有** ✗）。
fn write_duplicate_layer(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    type DupObject = (String, i64, Value, Value, Value, bool, bool, &'static str);
    let layer_id = require_str(args, "layer_id")?;
    let new_layer_id = args
        .get("new_layer_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("layer_{}", yanshi_core::Ulid::new().encode()));
    let (source, objects, order) = {
        let state = document_state(ctx)?;
        let Some(layer) = state.layers.get(layer_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("图层 {layer_id} 不存在")));
        };
        if layer.is_deleted() {
            return Err(err_detail!(ReferenceNotFound, format!("图层 {layer_id} 已被删除")));
        }
        let mut objects: Vec<DupObject> = state
            .objects
            .values()
            .filter(|object| !object.is_deleted() && object.layer_id == layer_id)
            .map(|object| {
                (
                    object.id.clone(),
                    object.z_index,
                    object.data.clone(),
                    json!(object.transform.matrix.to_vec()),
                    json!(object.transform.pivot.to_vec()),
                    object.visible,
                    object.locked,
                    object_type_name(object.object_type),
                )
            })
            .collect();
        objects.sort_by_key(|object| (object.1, object.0.clone()));
        let order: Vec<String> = state.alive_layers().iter().map(|l| l.id.clone()).collect();
        (
            json!({
                "name": layer.name,
                "type": format!("{:?}", layer.layer_type).to_lowercase(),
                "parent_id": layer.parent_id,
                "blend_mode": layer.blend_mode,
                "opacity": layer.opacity,
                "visible": layer.visible,
                "locked": layer.locked,
                "z_index": layer.z_index,
            }),
            objects,
            order,
        )
    };
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "{} 副本",
                source["name"].as_str().unwrap_or(layer_id.as_str())
            )
        });
    let position = order.iter().position(|id| id == &layer_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("图层 {layer_id} 不在存活图层序列里"))
    })? + 1;
    let mut target_order = order.clone();
    target_order.insert(position, new_layer_id.clone());
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let mut head = 0u64;
    let mut failure: Option<YanshiError> = None;
    let mut created_objects = 0usize;
    let mut skipped_objects = 0usize;
    let mut skipped_reason: Option<String> = None;
    let mut layer_payload = source.clone();
    layer_payload["layer_id"] = json!(new_layer_id);
    layer_payload["name"] = json!(name);
    let source_locked = layer_payload["locked"].as_bool().unwrap_or(false);
    layer_payload["locked"] = json!(false);
    match ctx.commit(AtomKind::CreateLayer, layer_payload) {
        Ok(result) => head = head.max(result.head_seq),
        Err(error) => failure = Some(error),
    }
    if failure.is_none() {
        for (_, z_index, data, matrix, pivot, visible, locked, object_type) in &objects {
            let object_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
            let payload = json!({
                "object_id": object_id,
                "layer_id": new_layer_id,
                "type": object_type,
                "z_index": z_index,
                "visible": visible,
                "locked": locked,
                "transform": {"matrix": matrix, "pivot": pivot},
                "data": data,
            });
            match ctx.commit(AtomKind::CreateObject, payload) {
                Ok(result) => {
                    head = head.max(result.head_seq);
                    created_objects += 1;
                }
                Err(error)
                    if error.code == yanshi_core::ErrorCode::ReferenceNotFound
                        && error.context.blob_hash.is_some() =>
                {
                    skipped_objects += 1;
                    skipped_reason = Some(format!(
                        "对象引用的 blob {} 不在存储里 ⇒ 已跳过该对象（图层其余部分照常复制）",
                        error.context.blob_hash.clone().unwrap_or_default()
                    ));
                }
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
    }
    if failure.is_none() && source_locked {
        match ctx.commit(
            AtomKind::SetProperty,
            json!({"layer_id": new_layer_id, "key": "locked", "value": true}),
        ) {
            Ok(result) => head = head.max(result.head_seq),
            Err(error) => failure = Some(error),
        }
    }
    if failure.is_none() {
        match ctx.commit(AtomKind::ReorderLayers, json!({ "order": target_order })) {
            Ok(result) => head = head.max(result.head_seq),
            Err(error) => failure = Some(error),
        }
    }
    ctx.changeset = previous;
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(json!({
        "ok": true,
        "layer_id": new_layer_id,
        "from": layer_id,
        "name": name,
        "objects": created_objects,
        "skipped_objects": skipped_objects,
        "skipped_reason": skipped_reason,
        "z_index": position,
        "changeset_id": changeset,
        "head": head,
    }))
}

fn write_reorder_layers(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let order = require_object(args, "order")?;
    let order = order.as_array().ok_or_else(|| missing("order"))?;
    let ids: Vec<String> = order
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if ids.len() != order.len() {
        return Err(err_detail!(InvalidArgument, "order 必须全部是图层 id 字符串"));
    }
    let state = document_state(ctx)?;
    let alive: BTreeSet<String> = state
        .alive_layers()
        .iter()
        .map(|layer| layer.id.clone())
        .collect();
    let provided: BTreeSet<String> = ids.iter().cloned().collect();
    if alive != provided {
        return Err(err_detail!(InvalidArgument, format!("order 必须是全部存活图层的完整顺序（期望 {} 个，实际 {} 个）", alive.len(), provided.len())));
    }
    let result = ctx.commit(AtomKind::ReorderLayers, json!({ "order": ids }))?;
    finish_mutation(ctx, &result, None)
}

fn write_reorder_objects(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let order = require_object(args, "order")?;
    let order = order.as_array().ok_or_else(|| missing("order"))?;
    let ids: Vec<String> = order
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if ids.len() != order.len() {
        return Err(err_detail!(InvalidArgument, "order 必须全部是对象 id 字符串"));
    }
    let state = document_state(ctx)?;
    if !state.layer_alive(layer_id.as_str()) {
        return Err(err_detail!(ReferenceNotFound, format!("图层 {layer_id} 不存在")));
    }
    let alive: Vec<String> = state
        .objects_in_layer(layer_id.as_str())
        .iter()
        .map(|object| object.id.clone())
        .collect();
    if alive.is_empty() {
        return Err(err_detail!(InvalidArgument, format!("图层 {layer_id} 没有对象，无可重排")));
    }
    let alive_set: BTreeSet<String> = alive.iter().cloned().collect();
    let provided: BTreeSet<String> = ids.iter().cloned().collect();
    if ids.len() != provided.len() {
        return Err(err_detail!(InvalidArgument, "order 含重复对象 id（重排须携带完整目标 z 序，不许重复）"));
    }
    if alive_set != provided {
        let missing: Vec<&String> = alive_set.difference(&provided).collect();
        let extra: Vec<&String> = provided.difference(&alive_set).collect();
        return Err(err_detail!(InvalidArgument, format!("order 必须是图层 {layer_id} 全部存活对象的完整顺序（期望 {} 个，实际 {} 个；缺失：{}；多余：{}）", alive_set.len(), provided.len(), missing .iter() .map(|id| id.as_str()) .collect::<Vec<_>>() .join("、"), extra .iter() .map(|id| id.as_str()) .collect::<Vec<_>>() .join("、"))));
    }
    let result = ctx.commit(
        AtomKind::ReorderObjects,
        json!({ "layer_id": layer_id, "order": ids }),
    )?;
    finish_mutation(ctx, &result, None)
}

/// **把一份大位图切成 256² 块并存好，返回索引哈希** ✓（第 170 轮 ✓）—— **(b1) 导入侧核心 ✓**。
fn build_bitmap_tile_index(
    ctx: &ToolContext<'_>,
    blob_hash: &str,
    mime: &str,
    width: u32,
    height: u32,
) -> Option<String> {
    use yanshi_render::bitmap_tiles::{
        split_into_tiles, BitmapIndex, BITMAP_INDEX_VERSION, BITMAP_TILE,
    };
    if blob_hash.is_empty() || width == 0 || height == 0 {
        return None;
    }
    let hash: yanshi_core::BlobHash = blob_hash.parse().ok()?;
    let store = ctx.workspace.store();
    let bytes = store.get(&hash).ok()?;
    let rgba8 = if mime == "image/png" {
        let (w, h, px) = yanshi_render::png::decode_png(&bytes)?;
        if w != width || h != height {
            return None; // 声明尺寸与像素不符 ⇒ 不切 ✓（宁可走原路 ✓）
        }
        px
    } else if mime == "image/jpeg" {
        let (w, h, px) = yanshi_render::jpeg::decode_jpeg(&bytes)?;
        if w != width || h != height {
            return None; // 声明尺寸与像素不符 ⇒ 不切 ✓（宁可走原路 ✓）
        }
        px
    } else if mime == "image/x-yanshi-raw" {
        bytes
    } else {
        return None;
    };
    let tiles = split_into_tiles(width, height, &rgba8)?;
    let mut hashes = Vec::with_capacity(tiles.len());
    for tile in &tiles {
        hashes.push(store.put(tile).ok()?.to_string());
    }
    let index = BitmapIndex {
        v: BITMAP_INDEX_VERSION,
        tile: BITMAP_TILE,
        width,
        height,
        tiles: hashes,
    };
    if !index.is_consistent() {
        return None;
    }
    let encoded = serde_json::to_vec(&index).ok()?;
    store.put(&encoded).ok().map(|h| h.to_string())
}

/// **★ `list_fonts`：列出可用字体族 ✗ ★**（**字体方案 Phase 3 ✓）★
fn read_list_fonts(_ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let db = crate::fonts::database(&[std::path::PathBuf::from("assets/fonts")]);
    let families = crate::fonts::families(db);
    Ok(json!({
        "fonts": families.iter().map(|f| json!({ "family": f })).collect::<Vec<_>>(),
        "count": families.len(),
    }))
}

/// **★ `draw_text` 的真字体路径 ✗ ★**（**字体方案 Phase 3 ✓）：**服务端栅格化 ⇒ 位图入库** ✓
fn write_draw_text_with_font(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    family: &str,
) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?.to_owned();
    let data = require_object(args, "data")?;
    let text = data.get("text").and_then(Value::as_str).unwrap_or_default();
    if text.is_empty() {
        return Err(err_detail!(InvalidArgument, "data.text 不能为空（真字体那条路也要有文本 ✓）"));
    }
    if text.contains('\n') {
        return Err(err_detail!(InvalidArgument, "真字体路径只支持单行文本（含换行符 \\n 时响亮拒绝 ⇒ 多行请分行调用，或用 font=builtin）"));
    }
    let size = data
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(24.0)
        .max(1.0) as f32;
    let align = data
        .get("align")
        .and_then(Value::as_str)
        .unwrap_or("left")
        .to_owned();
    let color = parse_color_arg(data.get("color"), "data.color").unwrap_or([0, 0, 0, 255]);
    let (pos_x, pos_y) = data
        .get("position")
        .map(parse_position)
        .unwrap_or((0.0, 0.0));
    let position = (pos_x.round() as i64, pos_y.round() as i64);
    let db = crate::fonts::database(&[std::path::PathBuf::from("assets/fonts")]);
    let layout = crate::fonts::layout_text(db, text, family, size, &align).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("找不到字体族「{family}」⇒ 先用 list_fonts 看有哪些可用（builtin 是内置位图图集 ✓）"))
    })?;
    let (width, height, rgba) = crate::fonts::rasterize_layout(&layout, color);
    let (anchor_x, anchor_y, anchor) =
        crate::fonts::text_anchor(&layout, (position.0 as f64, position.1 as f64), &align);
    let mut subset_blob: Option<String> = None;
    let mut subset_format: Option<&str> = None;
    let mut fallback_reason: Option<&str> = None;
    if crate::fonts::is_subset_allowlisted(family) {
        match crate::fonts::subset_layout(&layout) {
            Some(bytes) if bytes.len() <= crate::fonts::SUBSET_MAX_BYTES => {
                let hash = ctx.workspace.store().put(&bytes)?;
                subset_blob = Some(hash.to_string());
                subset_format = Some("ttf");
            }
            Some(_) => {
                fallback_reason = Some("subset_too_large");
            }
            None => {
                fallback_reason = Some("font_unavailable");
            }
        }
    } else {
        fallback_reason = Some("font_license_unknown");
    }
    let text_svg = subset_blob.is_some();
    let provenance = json!({
        "text": text,
        "font": family,
        "size": size,
        "font_size_svg": crate::fonts::effective_font_size(&layout),
        "color_rgba": [color[0], color[1], color[2], color[3]],
        "align": align,
        "position": [position.0, position.1],
        "baseline": {"x": anchor_x, "y": anchor_y},
        "anchor": anchor,
        "units_per_em": layout.units_per_em,
        "line_height_units": layout.line_height_units,
        "subset_blob": subset_blob,
        "subset_format": subset_format,
        "fallback_reason": fallback_reason,
    });
    let hash = ctx.workspace.store().put(&rgba)?;
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let import_args = json!({
        "layer_id": layer_id,
        "object_id": object_id,
        "bitmap": { "blob_hash": hash, "size": rgba.len(), "mime_type": "image/x-yanshi-raw" },
        "region": { "x": position.0, "y": position.1, "w": width, "h": height },
        "text_provenance": provenance,
    });
    let mut reply = write_import_image(ctx, &import_args)?;
    if let Some(map) = reply.as_object_mut() {
        map.insert("font".to_owned(), json!(family));
        map.insert("rasterized".to_owned(), json!(true));
        map.insert("font_pixels".to_owned(), json!([width, height]));
        map.insert("text_svg".to_owned(), json!(text_svg));
        map.insert("position".to_owned(), json!([position.0, position.1]));
        map.insert(
            "text_fallback_reason".to_owned(),
            fallback_reason.map_or(Value::Null, |reason| json!(reason)),
        );
        map.insert(
            "note".to_owned(),
            json!("真字体在服务端栅格化成位图（引擎渲染用）+ 记文本溯源 ⇒ export_svg 出真 <text>（子集已嵌入时）；要可编辑文本用 font=builtin"),
        );
    }
    Ok(reply)
}

/// 校验 `data.points` 非空（空点列会提交一个无意义的原子 —— 审计发现的静默接受）。
fn require_non_empty_points(args: &Value) -> Result<()> {
    let Some(points) = args
        .get("data")
        .and_then(|data| data.get("points"))
        .and_then(Value::as_array)
    else {
        return Ok(());
    };
    if points.is_empty() {
        return Err(err_detail!(InvalidArgument, "data.points 不能为空数组"));
    }
    Ok(())
}

/// **`fill_region`**（AI 画家需求 P0-1.1 ✓）：把 `shape` 映射成 `draw_shape` 认的 `geometry` ✓
fn write_fill_region(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let shape = require_object(args, "shape")?;
    let color = match args.get("color").cloned() {
        Some(color) => color,
        None if args.get("texture").and_then(Value::as_object).is_some() => {
            json!([0.0, 0.0, 0.0, 255.0])
        }
        None => {
            return Err(err_detail!(InvalidArgument, "缺少 color（{r,g,b,a} 或 #rrggbb）⇒ 纯色填充必填；给了 texture 时可省略" .to_string()));
        }
    };
    let mut texture = match args.get("texture") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text == "smooth" => None,
        Some(value @ Value::Object(_)) => {
            match value.get("type").and_then(Value::as_str) {
                Some("bitmap") | Some("region") => {
                    let patch = value.get("patch").and_then(Value::as_u64).unwrap_or(24);
                    let overlap = value.get("overlap").and_then(Value::as_u64).unwrap_or(6);
                    let candidates = value
                        .get("candidates")
                        .and_then(Value::as_u64)
                        .unwrap_or(200);
                    if !(4..=256).contains(&patch) {
                        return Err(err_detail!(InvalidArgument, format!("texture.patch 必须在 4..=256（像素），得到 {patch}")));
                    }
                    if overlap >= patch {
                        return Err(err_detail!(InvalidArgument, format!("texture.overlap 必须小于 patch（否则块无法推进），得到 overlap={overlap} / patch={patch}")));
                    }
                    if !(1..=4096).contains(&candidates) {
                        return Err(err_detail!(InvalidArgument, format!("texture.candidates 必须在 1..=4096，得到 {candidates}")));
                    }
                    match value.get("seam").and_then(Value::as_str) {
                        None | Some("linear") => {}
                        Some("min_error") => {}
                        Some(other) => {
                            return Err(err_detail!(InvalidArgument, format!("texture.seam 只能是 linear（min_error 尚未实现），得到 {other:?}")));
                        }
                    }
                    if let Some(ramp) = value.get("brightness_ramp") {
                        let ramp = ramp.as_object().ok_or_else(|| {
                            err_detail!(InvalidArgument, "texture.brightness_ramp 必须是对象 {axis, at_start, at_end}" .to_string())
                        })?;
                        let axis = ramp.get("axis").and_then(Value::as_str).unwrap_or("x");
                        if axis != "x" && axis != "y" {
                            return Err(err_detail!(InvalidArgument, format!("texture.brightness_ramp.axis 只能是 x / y，得到 {axis:?}")));
                        }
                        for name in ["at_start", "at_end"] {
                            match ramp.get(name) {
                                None => {}
                                Some(Value::Number(_)) => {
                                    let v = ramp[name].as_f64().unwrap_or(0.0);
                                    if !(0.0..=255.0).contains(&v) {
                                        return Err(err_detail!(InvalidArgument, format!("texture.brightness_ramp.{name} 必须在 0..=255（亮度），得到 {v}")));
                                    }
                                }
                                Some(other) => {
                                    return Err(err_detail!(InvalidArgument, format!("texture.brightness_ramp.{name} 必须是数字（0..=255 亮度），得到 {other}")));
                                }
                            }
                        }
                    }
                    if value
                        .get("brightness_match")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        return Err(err_detail!(InvalidArgument, "texture.brightness_match（按位置的源亮度匹配）**暂不可用** ⇒ 实测：同一次填充会渲染**多趟**，**整层那一趟**能读到目标下方的墙 ✓、**对象级那一趟读不到**（自建缓冲）✗ ⇒ 而采样/导出读的是**后一趟** ✗ ⇒ 亮度项**实际不参与**（实测「开/关」结果完全相同 ✗）⇒ 所以现在**拒绝**这个键，而不是给一个不生效的旋钮 ✗" .to_string()));
                    }
                    match value.get("mode").and_then(Value::as_str) {
                        None | Some("tile") => {}
                        Some("patch") => {}
                        Some(other) => {
                            return Err(err_detail!(InvalidArgument, format!("texture.mode 只能是 tile（patch 尚未实现），得到 {other:?}")));
                        }
                    }
                    let is_region = value.get("type").and_then(Value::as_str) == Some("region");
                    let allowed: &[&str] = if is_region {
                        &[
                            "type",
                            "source",
                            "min_distance",
                            "min_distance_from_target",
                            "jitter",
                            "layer_id",
                            "mode",
                            "patch",
                            "overlap",
                            "candidates",
                            "seam",
                            "brightness_match",
                            "brightness_ramp",
                        ]
                    } else {
                        &[
                            "type",
                            "blob",
                            "blob_hash",
                            "source",
                            "width",
                            "height",
                            "mime_type",
                            "min_distance",
                            "min_distance_from_target",
                            "jitter",
                            "mode",
                            "patch",
                            "overlap",
                            "candidates",
                            "seam",
                            "brightness_match",
                            "brightness_ramp",
                        ]
                    };
                    if let Some(object) = value.as_object() {
                        for key in object.keys() {
                            if !allowed.contains(&key.as_str()) {
                                let hint = match key.as_str() {
                                    "blobhash" | "blobHash" | "blob-hash" => {
                                        " ⇒ 你是想写 `blob_hash` 吗？"
                                    }
                                    "mime" | "mimeType" | "mime-type" => {
                                        " ⇒ 你是想写 `mime_type` 吗？"
                                    }
                                    "mindistance" | "minDistance" => {
                                        " ⇒ 你是想写 `min_distance` 吗？"
                                    }
                                    _ => "",
                                };
                                return Err(err_detail!(InvalidArgument, format!("texture 里有未知键 `{key}`（{}{}）⇒ 可用键：{} ⇒ 拼错的键**不会被静默忽略** ✓（静默忽略会让参数「看起来设了却没生效」✗）", if is_region { "region 形态" } else { "bitmap 形态" }, hint, allowed.join(" / "))));
                            }
                        }
                    }
                }
                other => {
                    return Err(err_detail!(InvalidArgument, format!("texture.type 只能是 bitmap 或 region，得到 {other:?}")));
                }
            }
            Some(value.clone())
        }
        Some(other) => {
            return Err(err_detail!(InvalidArgument, format!("texture 必须是对象（{{\"type\":\"bitmap\",…}}）或缺省/\"smooth\"，得到 {other}")));
        }
    };
    let kind = shape
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| shape.get("kind").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if shape.get("subpaths").is_some() || shape.get("d").is_some() {
                "path".to_owned()
            } else {
                "rect".to_owned()
            }
        });
    {
        const SHAPE_KEYS: &[&str] = &[
            "type",
            "kind",
            "bbox",
            "x",
            "y",
            "w",
            "h",
            "width",
            "height",
            "cx",
            "cy",
            "rx",
            "ry",
            "points",
            "subpaths",
            "d",
            "fill_rule",
            "feather",
            "radius",
            "round",
            "rotation",
            "opacity",
            "radius_x",
            "radius_y",
        ];
        if let Some(object) = shape.as_object() {
            for key in object.keys() {
                if !SHAPE_KEYS.contains(&key.as_str()) {
                    let hint = match key.as_str() {
                        "fether" | "freather" | "feathre" => " ⇒ 你是想写 `feather` 吗？",
                        "widht" | "with" | "widh" => " ⇒ 你是想写 `width` 吗？",
                        "heigth" | "hight" => " ⇒ 你是想写 `height` 吗？",
                        "fillrule" | "fillRule" => " ⇒ 你是想写 `fill_rule` 吗？",
                        "subpath" | "subPath" => " ⇒ 你是想写 `subpaths` 吗？",
                        _ => "",
                    };
                    return Err(err_detail!(InvalidArgument, format!("shape 里有未知键 `{key}`{hint}（形态 {}）⇒ 可用键：{} ⇒ 这个键**不会被静默忽略** ✓（静默忽略会让参数「看起来设了却没生效」✗）", kind, SHAPE_KEYS.join(" / "))));
                }
            }
        }
    }
    let number =
        |key: &str, default: f64| shape.get(key).and_then(Value::as_f64).unwrap_or(default);
    let feather = shape
        .get("feather")
        .and_then(Value::as_f64)
        .or_else(|| args.get("feather").and_then(Value::as_f64))
        .unwrap_or(0.0)
        .max(0.0);
    let geometry = match kind.as_str() {
        "rect" => json!({
            "kind": "rect",
            "bbox": {
                "x": number("x", 0.0),
                "y": number("y", 0.0),
                "w": shape.get("width").and_then(Value::as_f64).unwrap_or_else(|| number("w", 0.0)),
                "h": shape.get("height").and_then(Value::as_f64).unwrap_or_else(|| number("h", 0.0)),
            },
            "feather": feather,
        }),
        "ellipse" => {
            let (cx, cy) = (number("cx", 0.0), number("cy", 0.0));
            let (rx, ry) = (number("rx", 0.0), number("ry", 0.0));
            json!({
                "kind": "ellipse",
                "bbox": {"x": cx - rx, "y": cy - ry, "w": rx * 2.0, "h": ry * 2.0},
                "feather": feather,
            })
        }
        "polygon" => {
            let points = shape.get("points").cloned().ok_or_else(|| {
                err_detail!(InvalidArgument, "polygon 需要 points（[[x,y], …]）".to_string())
            })?;
            let array = points.as_array().ok_or_else(|| {
                err_detail!(InvalidArgument, format!("polygon 的 points 必须是**数组的数组** `[[x, y], …]` ⇒ 收到的是 {points} ⇒ 字典点 `{{'x': …, 'y': …}}` 不受支持（以前会被静默接受、然后渲染器跳过 ⇒ 画面里「没有这个形状」而 API 却报 ok:true ✗）"))
            })?;
            if array.len() < 3 {
                return Err(err_detail!(InvalidArgument, format!("polygon 至少需要 3 个点（收到 {} 个）⇒ 形状 `[[x, y], …]`", array.len())));
            }
            for (index, point) in array.iter().enumerate() {
                let pair = point.as_array().ok_or_else(|| {
                    err_detail!(InvalidArgument, format!("points[{index}] 必须是 `[x, y]` 这类**两个数的数组** ⇒ 收到的是 {point}"))
                })?;
                if pair.len() < 2 || pair[0].as_f64().is_none() || pair[1].as_f64().is_none() {
                    return Err(err_detail!(InvalidArgument, format!("points[{index}] 必须是两个**数字** `[x, y]` ⇒ 收到的是 {point}")));
                }
            }
            json!({"kind": "polygon", "points": points, "feather": feather})
        }
        "path" => {
            let fill_rule = shape
                .get("fill_rule")
                .and_then(Value::as_str)
                .unwrap_or("evenodd")
                .to_owned();
            let subpaths = if let Some(existing) = shape.get("subpaths") {
                existing.clone()
            } else if let Some(d) = shape.get("d").and_then(Value::as_str) {
                crate::tools::parse_svg_d(d).map_err(|reason| {
                    err_detail!(InvalidArgument, format!("`shape.d` 解析失败：{reason} ⇒ **路径语法**照 SVG 的 M/L/C/Q/H/V/Z （支持小写相对命令）✓"))
                })?
            } else {
                return Err(err_detail!(InvalidArgument, "`shape.type` 是 path ⇒ **必须给 `d`（SVG 路径字符串）或 `subpaths`** ✓".to_owned()));
            };
            json!({
                "kind": "path",
                "subpaths": subpaths,
                "fill_rule": fill_rule,
                "feather": feather,
            })
        }
        other => {
            return Err(err_detail!(InvalidArgument, format!("未知形状 {other} ⇒ **`fill_region` 的 `shape` 接受 rect / ellipse / polygon / path** ✓（path 给 `d` 或 `subpaths`，`fill_rule` 可选 evenodd/nonzero）")))
        }
    };
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let color = if let Some(object) = color.as_object() {
        let all_linear = ["r", "g", "b", "a"]
            .iter()
            .filter_map(|key| object.get(*key).and_then(Value::as_f64))
            .all(|f| f <= 1.0);
        let opaque = if all_linear { 1.0 } else { 255.0 };
        let mut existing_a = object.get("a").and_then(Value::as_f64).unwrap_or(opaque);
        if !all_linear && existing_a == 1.0 {
            existing_a = 255.0;
        }
        let alpha = existing_a * opacity;
        let mut copy = object.clone();
        copy.insert("a".to_string(), json!(alpha.clamp(0.0, opaque)));
        Value::Object(copy)
    } else if let Some(items) = color.as_array() {
        let mut copy: Vec<Value> = items.clone();
        let all_linear = copy.iter().all(|v| v.as_f64().is_some_and(|f| f <= 1.0));
        let opaque = if all_linear { 1.0 } else { 255.0 };
        let mut existing = copy.get(3).and_then(Value::as_f64).unwrap_or(opaque);
        if !all_linear && existing == 1.0 {
            existing = 255.0;
        }
        let alpha = (existing * opacity).clamp(0.0, opaque);
        if copy.len() >= 4 {
            copy[3] = json!(alpha);
        } else {
            while copy.len() < 3 {
                copy.push(json!(0.0));
            }
            copy.push(json!(alpha));
        }
        Value::Array(copy)
    } else if color.is_string() {
        let [r, g, b, a] = parse_colour_value(&color, "color")?;
        json!({
            "r": r,
            "g": g,
            "b": b,
            "a": (a as f64 * opacity).round().clamp(0.0, 255.0)
        })
    } else {
        color
    };
    let mut texture_from_region = false;
    let mut texture_region_layer: Option<String> = None;
    if let Some(spec) = texture.clone() {
        if spec.get("type").and_then(Value::as_str) == Some("region") {
            let source = spec
                .get("source")
                .and_then(yanshi_core::Bbox::from_value)
                .ok_or_else(|| {
                    err_detail!(InvalidArgument, "texture.type=region 需要 source（{x,y,w,h}：从文档哪块取纹理）" .to_string())
                })?;
            if source.w <= 0.0 || source.h <= 0.0 {
                return Err(err_detail!(InvalidArgument, "texture.source 面积为 0（宽高都要 > 0）⇒ region 取不到任何像素" .to_string()));
            }
            let layer_scope = spec
                .get("layer_id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .map(str::to_owned);
            let (_, _, raw) = match &layer_scope {
                Some(layer) => ctx
                    .workspace
                    .render_region_raw_layer(&ctx.doc_id, source, layer)?,
                None => ctx.workspace.render_region_raw(&ctx.doc_id, source)?,
            };
            let hash = ctx.workspace.store().put(&raw)?;
            let mut converted = json!({
                "type": "bitmap",
                "blob_hash": hash.as_str(),
                "source": {"x": source.x, "y": source.y, "w": source.w, "h": source.h},
                "width": source.w as u64,
                "height": source.h as u64,
                "mime_type": "image/x-yanshi-raw",
            });
            for key in [
                "min_distance",
                "min_distance_from_target",
                "jitter",
                "mode",
                "patch",
                "overlap",
                "candidates",
                "seam",
                "brightness_match",
            ] {
                if let Some(value) = spec.get(key) {
                    converted[key] = value.clone();
                }
            }
            texture_region_layer = layer_scope.clone();
            texture = Some(converted);
            texture_from_region = true;
        }
    }
    let mut texture_mime: Option<String> = None;
    let mut texture_jitter: f64 = 0.0;
    if let Some(spec) = texture.as_mut() {
        texture_mime = Some(validate_texture_blob(ctx, spec)?);
        texture_jitter = match spec.get("jitter").and_then(Value::as_f64) {
            Some(value) if (0.0..=1.0).contains(&value) => value,
            Some(value) => {
                return Err(err_detail!(InvalidArgument, format!("texture.jitter 必须在 0.0..=1.0（0 = 原样平铺，1 = 每块最多平移半块），得到 {value}")));
            }
            None => 0.0,
        };
    }
    let mut texture_gap: Option<f64> = None;
    let mut texture_tiles: Option<f64> = None;
    let mut texture_warnings: Vec<String> = Vec::new();
    if let Some(spec) = &texture {
        let target = geometry
            .get("bbox")
            .and_then(yanshi_core::Bbox::from_value)
            .or_else(|| {
                yanshi_render::object::parse_path_subpaths(&geometry)
                    .ok()
                    .and_then(|parsed| yanshi_render::object::path_control_bbox(&parsed.subpaths))
                    .map(|(x, y, w, h)| yanshi_core::Bbox::new(x, y, w, h))
            })
            .ok_or_else(|| {
                err_detail!(InvalidArgument, "纹理填充需要目标形状能解析出 bbox（rect/ellipse/polygon 都有）" .to_string())
            })?;
        let source = spec
            .get("source")
            .and_then(yanshi_core::Bbox::from_value)
            .ok_or_else(|| {
                err_detail!(InvalidArgument, "texture 缺少 source（{x,y,w,h}，源矩形，文档坐标）".to_string())
            })?;
        let gap = rect_gap(&source, &target);
        let min_distance = spec
            .get("min_distance")
            .or_else(|| spec.get("min_distance_from_target"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .max(0.0);
        if gap < min_distance {
            return Err(err_detail!(InvalidArgument, format!("texture.source 离目标太近：间距 {gap:.1}px < min_distance {min_distance:.1}px ⇒ 会采到边缘过渡色（外部 `test1` 的红褐竖痕就是这么来的）⇒ 把 source 挪远，或显式把 min_distance 调小（缺省 0 = 不拦）")));
        }
        texture_gap = Some(gap);
        if spec.get("mode").and_then(Value::as_str) == Some("patch") {
            let patch = spec.get("patch").and_then(Value::as_u64).unwrap_or(24) as f64;
            let width = spec.get("width").and_then(Value::as_u64).unwrap_or(0) as f64;
            let height = spec.get("height").and_then(Value::as_u64).unwrap_or(0) as f64;
            let pool = (width - patch + 1.0).max(1.0) * (height - patch + 1.0).max(1.0);
            if pool < 64.0 {
                texture_warnings.push(format!(
                    "`mode:patch` 的**候选池只有 {pool:.0} 个位置**（源图 {width:.0}×{height:.0}、patch={patch:.0}）\
                     ⇒ 合成的「块选择」会反复落在少数几种 ⇒ **棋盘格 / 人形**（外部第 81 次实测 ✗）\
                     ⇒ 建议：① 源区取**大**一些（他们的草地整块约 260×180 ✓）；② 或把 `patch` 调到 8~12 ✓"
                ));
            }
        }
        let tiles = (target.w * target.h) / (source.w * source.h).max(f64::MIN_POSITIVE);
        texture_tiles = Some(tiles);
        if tiles >= 12.0 {
            texture_warnings.push(format!(
                "纹理源块会被平铺约 {tiles:.0} 次 ⇒ 源里的**特征图案**会被反复复制（外部第 78 次实测的\"图案重复\" ✗）\
                 ⇒ 建议：① 源块取 **30~50px** 的**同质区**（无花/石头/人物残影 ✓）；② 把 `jitter` 调到 0.3~0.85 ✓；\
                 ③ 源块离洞 ≥ `min_distance`（缺省 25px）✓"
            ));
        }
    }
    let mut data = json!({"geometry": geometry, "color": color});
    if let Some(texture) = &texture {
        data["texture"] = texture.clone();
    }
    let drawn = write_draw(
        ctx,
        &json!({
            "layer_id": layer_id,
            "data": data,
        }),
        AtomKind::DrawShape,
    )?;
    let texture_out = match (&texture, texture_gap) {
        (Some(spec), Some(gap)) => json!({
            "type": "bitmap",
            "mode": spec.get("mode").and_then(Value::as_str).unwrap_or("tile"),
            "brightness_match": spec
                .get("brightness_match")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            "brightness_ramp": spec.get("brightness_ramp").cloned().unwrap_or(Value::Null),
            "seam": spec.get("seam").and_then(Value::as_str).unwrap_or("linear"),
            "source_gap_px": gap,
            "mime_type": texture_mime.clone().unwrap_or_default(),
            "jitter": texture_jitter,
            "tiles": texture_tiles,
            "from_region": texture_from_region,
            "layer_id": texture_region_layer,
        }),
        _ => Value::Null,
    };
    let mut response = json!({
        "ok": true,
        "shape": kind,
        "opacity": opacity,
        "texture": texture_out,
        "drawn": drawn,
    });
    if !texture_warnings.is_empty() {
        response["warnings"] = json!(texture_warnings);
    }
    Ok(response)
}

/// **纹理 blob 早校验** ✓（外部第 74 次报告 ✗）：返回**生效的 MIME** ✓。
fn validate_texture_blob(ctx: &mut ToolContext<'_>, spec: &mut Value) -> Result<String> {
    let hash_text = spec
        .get("blob_hash")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            err_detail!(InvalidArgument, "texture 缺少 blob_hash（源位图的内容哈希）".to_string())
        })?
        .to_string();
    let hash: yanshi_core::BlobHash = hash_text.parse().map_err(|_| {
        err_detail!(InvalidArgument, format!("texture.blob_hash 非法：{hash_text}"))
    })?;
    let bytes = ctx.workspace.store().get(&hash).map_err(|_| {
        err_detail!(ReferenceNotFound, format!("texture.blob_hash 指向的 blob 不在存储里：{hash_text} ⇒ 先用 put_blob 上传"))
    })?;
    let (width, height) = (
        spec.get("width").and_then(Value::as_u64).unwrap_or(0) as usize,
        spec.get("height").and_then(Value::as_u64).unwrap_or(0) as usize,
    );
    if width == 0 || height == 0 {
        return Err(err_detail!(InvalidArgument, "texture 缺少 width/height（源位图的像素尺寸，用来校验字节数 ✓）".to_string()));
    }
    let declared = spec
        .get("mime_type")
        .and_then(Value::as_str)
        .unwrap_or("image/x-yanshi-raw")
        .to_string();
    let png_magic = bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    let effective = if declared == "image/x-yanshi-raw" && png_magic {
        "image/png".to_string()
    } else {
        declared.clone()
    };
    match effective.as_str() {
        "image/x-yanshi-raw" => {
            let want = width * height * 4;
            if bytes.len() != want {
                return Err(err_detail!(InvalidArgument, format!("texture.blob_hash 的字节数与 raw RGBA 不符：按 {}×{}×4 应为 {want} 字节，                         实际 {} 字节 ⇒ 若这是一张 **PNG**，请给 `mime_type:\"image/png\"`                         （也可省略 mime，我会按文件头认出它 ✓）；否则请上传 raw RGBA", width, height, bytes.len())));
            }
        }
        "image/png" => {
            let Some((pw, ph, _)) = yanshi_render::png::decode_png(&bytes) else {
                return Err(err_detail!(InvalidArgument, format!("texture.blob_hash 声明为 image/png 但**解不开**（{} 字节）⇒ 检查上传的字节", bytes.len())));
            };
            if (pw as usize, ph as usize) != (width, height) {
                return Err(err_detail!(InvalidArgument, format!("texture.blob_hash 的 PNG 尺寸是 {pw}×{ph}，与 width/height 声明的 {width}×{height} 不符")));
            }
        }
        other => {
            return Err(err_detail!(InvalidArgument, format!("texture.blob_hash 的 mime_type 只支持 image/x-yanshi-raw（raw RGBA）与 image/png，得到 {other}")));
        }
    }
    if effective != declared {
        if let Some(object) = spec.as_object_mut() {
            object.insert("mime_type".to_owned(), json!(effective));
        }
    }
    Ok(effective)
}

/// **两个矩形之间的最短间距**（像素 ✓；重叠或相切 ⇒ 0 ✓）。
fn rect_gap(a: &yanshi_core::Bbox, b: &yanshi_core::Bbox) -> f64 {
    let dx = (a.x - b.right()).max(b.x - a.right()).max(0.0);
    let dy = (a.y - b.bottom()).max(b.y - a.bottom()).max(0.0);
    (dx * dx + dy * dy).sqrt()
}

/// draw_* 回执的像素取证（P-12）：落笔前像素 + 单对象覆盖 tile，内存里合成比对。
struct EvidenceBefore {
    /// 取证用的区域（整数对齐，已按画布裁剪）。
    bbox: Bbox,
    /// 渲染返回的宽。
    width: u32,
    /// 渲染返回的高。
    height: u32,
    /// 行主序 RGBA8，`width × height × 4`。
    pixels: Vec<u8>,
}

/// draw_* 的像素取证结果（P-12）。
struct DrawEvidence {
    /// 对象覆盖（tile 里 alpha>0 的像素，含画布外）；erase 例外：实际擦除的像素
    painted: usize,
    /// 画布内的对象覆盖；erase 例外：同 `painted`（区域比较只覆盖画布内）。
    clipped: usize,
    /// 画布内的足迹（对 draw 恒等于 `clipped`；erase 同 `clipped`）。
    footprint: usize,
    /// 画布内覆盖像素的 alpha 之和（Σalpha，与 `brush_stroke` 的 `ink_mass` 同口径）。
    ink_mass: u64,
    /// 合成后 RGB 单通道最大差（alpha 不参与）。
    max_delta: u8,
    /// 差值分布（只统计覆盖到的像素）。
    distribution: DeltaDistribution,
}

/// 整数对齐（P-12）：左上取 floor、右下取 ceil ⇒ 像素格与文档整数坐标对上，
fn align_bbox(bbox: Bbox) -> Bbox {
    let x0 = bbox.x.floor();
    let y0 = bbox.y.floor();
    let x1 = bbox.right().ceil();
    let y1 = bbox.bottom().ceil();
    Bbox::new(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
}

/// 点列的包围盒（P-12）：`[[x,y], [x,y,p], [x,y,p,t], ...]` 只取前两元。
fn points_bbox(data: &Value) -> Option<Bbox> {
    let points = data.get("points")?.as_array()?;
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for point in points {
        let Some(pair) = point.as_array() else {
            continue;
        };
        let (Some(x), Some(y)) = (
            pair.first().and_then(Value::as_f64),
            pair.get(1).and_then(Value::as_f64),
        ) else {
            continue;
        };
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    if !min_x.is_finite() {
        return None;
    }
    Some(Bbox::new(min_x, min_y, max_x - min_x, max_y - min_y))
}

/// 取证用的脏区估计（P-12）：提交之前按几何算，提交之后用 `dirty_bbox` 验算。
fn draw_evidence_bbox(data: &Value, kind: AtomKind) -> Option<Bbox> {
    let expand = |bbox: Bbox, margin: f64| {
        Bbox::new(
            bbox.x - margin,
            bbox.y - margin,
            bbox.w + 2.0 * margin,
            bbox.h + 2.0 * margin,
        )
    };
    match kind {
        AtomKind::DrawStroke => {
            let size = data.get("size").and_then(Value::as_f64).unwrap_or(4.0);
            points_bbox(data).map(|bbox| expand(bbox, size + 1.0))
        }
        AtomKind::Erase => {
            let size = data.get("size").and_then(Value::as_f64).unwrap_or(24.0);
            points_bbox(data).map(|bbox| expand(bbox, size + 1.0))
        }
        AtomKind::DrawShape => {
            let margin = data
                .get("stroke_width")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .max(0.0)
                / 2.0
                + data
                    .get("geometry")
                    .and_then(|g| g.get("feather"))
                    .or_else(|| data.get("feather"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .max(0.0)
                + 1.0;
            let base = data
                .get("geometry")
                .and_then(|g| g.get("bbox"))
                .or_else(|| data.get("bbox"))
                .and_then(|value| parse_bbox(value).ok())
                .or_else(|| {
                    let mut flat = Vec::new();
                    let subpaths = data.get("geometry")?.get("subpaths")?.as_array()?;
                    for subpath in subpaths {
                        if let Some(start) = subpath.get("start") {
                            flat.push(start.clone());
                        }
                        for segment in subpath
                            .get("segments")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                        {
                            for key in ["to", "c1", "c2"] {
                                if let Some(point) = segment.get(key) {
                                    flat.push(point.clone());
                                }
                            }
                        }
                    }
                    points_bbox(&json!({ "points": flat }))
                })?;
            Some(expand(base, margin))
        }
        AtomKind::Fill => {
            data.get("bbox")
                .and_then(|value| parse_bbox(value).ok())
                .map(|bbox| expand(bbox, 1.0))
        }
        AtomKind::DrawText => {
            let (px, py) = data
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
                    data.get("bbox")
                        .and_then(Bbox::from_value)
                        .map(|b| (b.x, b.y))
                })?;
            let size = data.get("size").and_then(Value::as_f64).unwrap_or(24.0);
            let len = data
                .get("text")
                .and_then(Value::as_str)
                .map(str::chars)
                .map(Iterator::count)
                .unwrap_or(0) as f64;
            Some(Bbox::new(
                px - len * size,
                py - size,
                (2.0 * len * size).max(1.0),
                3.0 * size,
            ))
        }
        _ => None,
    }
}

/// 取证要的落笔前像素（P-12）：提交之前渲染脏区。
fn draw_evidence_capture(
    ctx: &mut ToolContext<'_>,
    data: &Value,
    kind: AtomKind,
) -> (Option<EvidenceBefore>, Option<String>) {
    if ctx.silent {
        return (
            None,
            Some(
                "静默调用不渲染：取证字段不提供（silent 批量不产生额外渲染；要取证请用非静默调用，或用 get_render_status / sample_colors 事后核对）"
                    .to_owned(),
            ),
        );
    }
    if !ctx.wait_for_render {
        return (
            None,
            Some(
                "wait_for_render=false 时不渲染：取证字段不提供（本次调用不产生渲染；要取证请用缺省的 wait_for_render=true）"
                    .to_owned(),
            ),
        );
    }
    let Some(bbox) = draw_evidence_bbox(data, kind) else {
        return (
            None,
            Some("取证区域算不出来（该画法未建模包围盒）：本次调用不提供取证字段".to_owned()),
        );
    };
    let Some((canvas_w, canvas_h)) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
    else {
        return (None, Some("文档未打开：取证字段不提供".to_owned()));
    };
    let clipped = Bbox::new(
        bbox.x.max(0.0),
        bbox.y.max(0.0),
        (bbox.right().min(canvas_w as f64) - bbox.x.max(0.0)).max(0.0),
        (bbox.bottom().min(canvas_h as f64) - bbox.y.max(0.0)).max(0.0),
    );
    if clipped.is_empty() {
        return (
            None,
            Some("取证区域在画布外：本次调用不提供取证字段".to_owned()),
        );
    }
    let aligned = align_bbox(clipped);
    let started = std::time::Instant::now();
    let rendered = ctx.workspace.render_region_raw(&ctx.doc_id, aligned);
    ctx.time(Phase::Preview, started);
    match rendered {
        Ok((width, height, pixels)) => (
            Some(EvidenceBefore {
                bbox: aligned,
                width,
                height,
                pixels,
            }),
            None,
        ),
        Err(error) => (None, Some(format!("落笔前渲染失败：{error}"))),
    }
}

/// 两块同尺寸 RGBA 缓冲的 RGB 差（P-12；纯函数）。
fn compare_pixel_buffers(before: &[u8], after: &[u8]) -> Option<(u8, DeltaDistribution)> {
    if before.len() != after.len() || before.len() % 4 != 0 {
        return None;
    }
    let mut max_delta = 0u8;
    let mut hist = [0u32; 256];
    for at in (0..before.len()).step_by(4) {
        let mut pixel_delta: u8 = 0;
        for channel in 0..3 {
            let diff = (i32::from(after[at + channel]) - i32::from(before[at + channel]))
                .unsigned_abs()
                .min(255) as u8;
            pixel_delta = pixel_delta.max(diff);
        }
        max_delta = max_delta.max(pixel_delta);
        if pixel_delta > 0 {
            hist[pixel_delta as usize] += 1;
        }
    }
    Some((max_delta, delta_distribution(&hist)))
}

/// tile 与落笔前像素合成比对（P-12；纯函数）。
fn draw_evidence_compare(
    before: &EvidenceBefore,
    tile: (u32, u32, Vec<u8>),
    tile_bbox: Bbox,
    canvas: (u32, u32),
) -> Option<DrawEvidence> {
    let (tile_w, tile_h, tile_pixels) = tile;
    let (before_w, before_h) = (before.width, before.height);
    if tile_pixels.len() != (tile_w as usize) * (tile_h as usize) * 4
        || before.pixels.len() != (before_w as usize) * (before_h as usize) * 4
    {
        return None;
    }
    let tile_x0 = tile_bbox.x as i32;
    let tile_y0 = tile_bbox.y as i32;
    let before_x0 = before.bbox.x as i32;
    let before_y0 = before.bbox.y as i32;
    let mut composited = before.pixels.clone();
    let mut painted = 0usize;
    let mut clipped = 0usize;
    let mut ink_mass = 0u64;
    for j in 0..tile_h {
        for i in 0..tile_w {
            let at = ((j * tile_w + i) * 4) as usize;
            let alpha = i32::from(tile_pixels[at + 3]);
            if alpha == 0 {
                continue;
            }
            painted += 1;
            let doc_x = tile_x0 + i as i32;
            let doc_y = tile_y0 + j as i32;
            let in_canvas =
                doc_x >= 0 && doc_y >= 0 && doc_x < canvas.0 as i32 && doc_y < canvas.1 as i32;
            if !in_canvas {
                continue;
            }
            clipped += 1;
            ink_mass += alpha as u64;
            let bx = doc_x - before_x0;
            let by = doc_y - before_y0;
            if bx < 0 || by < 0 || bx >= before_w as i32 || by >= before_h as i32 {
                continue;
            }
            let old_at = ((by as u32 * before_w + bx as u32) * 4) as usize;
            for channel in 0..3 {
                composited[old_at + channel] = ((i32::from(tile_pixels[at + channel]) * alpha
                    + i32::from(before.pixels[old_at + channel]) * (255 - alpha))
                    / 255) as u8;
            }
        }
    }
    let (max_delta, distribution) = compare_pixel_buffers(&before.pixels, &composited)?;
    Some(DrawEvidence {
        painted,
        clipped,
        footprint: clipped,
        ink_mass,
        max_delta,
        distribution,
    })
}

/// erase 的取证比对（P-12；纯函数）。
fn draw_evidence_compare_erase(
    before: &EvidenceBefore,
    after: (u32, u32, Vec<u8>),
) -> Option<DrawEvidence> {
    let (after_w, after_h, after_pixels) = after;
    if after_w != before.width
        || after_h != before.height
        || after_pixels.len() != before.pixels.len()
    {
        return None;
    }
    let (max_delta, distribution) = compare_pixel_buffers(&before.pixels, &after_pixels)?;
    let changed = distribution.changed_pixels as usize;
    Some(DrawEvidence {
        painted: changed,
        clipped: changed,
        footprint: changed,
        ink_mass: 0,
        max_delta,
        distribution,
    })
}

/// 把取证字段贴到 draw_* 回执上（P-12）。
#[allow(clippy::too_many_arguments)]
fn attach_draw_evidence(
    response: &mut Value,
    ctx: &mut ToolContext<'_>,
    result: &CommitResult,
    kind: AtomKind,
    layer_id: &str,
    object_id: &str,
    blend_non_normal: bool,
    before: Option<EvidenceBefore>,
    skip: Option<String>,
) {
    let attach_fields = |response: &mut Value, evidence: &DrawEvidence| {
        response["painted_pixels"] = json!(evidence.painted);
        response["painted_pixels_clipped"] = json!(evidence.clipped);
        response["ink_footprint_pixels"] = json!(evidence.footprint);
        response["ink_pixels"] = json!(evidence.footprint);
        response["ink_mass"] = json!(evidence.ink_mass);
        response["max_channel_delta"] = json!(evidence.max_delta);
        response["delta_regime"] = json!("canvas_base");
        response["delta_median"] = json!(evidence.distribution.median);
        response["delta_p90"] = json!(evidence.distribution.p90);
        response["delta_p99"] = json!(evidence.distribution.p99);
        response["changed_pixels"] = json!(evidence.distribution.changed_pixels);
        let (landed_reason, landed) = landed_reason(
            evidence.clipped as u64,
            evidence.footprint as u64,
            u64::from(evidence.max_delta),
        );
        response["landed"] = json!(landed);
        response["landed_reason"] = json!(landed_reason);
    };
    let set_nulls = |response: &mut Value, note: String| {
        for key in [
            "painted_pixels",
            "painted_pixels_clipped",
            "ink_footprint_pixels",
            "ink_pixels",
            "ink_mass",
            "max_channel_delta",
            "delta_regime",
            "delta_median",
            "delta_p90",
            "delta_p99",
            "changed_pixels",
            "landed",
            "landed_reason",
        ] {
            response[key] = Value::Null;
        }
        response["evidence_note"] = json!(note);
    };
    if let Some(reason) = skip {
        set_nulls(response, reason);
        return;
    }
    let Some(before) = before else {
        set_nulls(
            response,
            "取证未取到落笔前像素（内部原因）：本次调用不提供取证字段".to_owned(),
        );
        return;
    };
    let Some(dirty) = result.dirty_bbox else {
        set_nulls(
            response,
            "脏区为空：渲染器认为本笔不改像素（重复提交时 dirty_bbox 为空，见 duplicate 字段）"
                .to_owned(),
        );
        return;
    };
    let tile_bbox = align_bbox(Bbox::new(dirty[0], dirty[1], dirty[2], dirty[3]));
    if tile_bbox.x < before.bbox.x
        || tile_bbox.y < before.bbox.y
        || tile_bbox.right() > before.bbox.right()
        || tile_bbox.bottom() > before.bbox.bottom()
    {
        set_nulls(
            response,
            "脏区超出预渲染范围（包围盒估计偏小）：本次调用不提供取证字段".to_owned(),
        );
        return;
    }
    let Some((canvas_w, canvas_h)) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
    else {
        set_nulls(response, "文档未打开：取证字段不提供".to_owned());
        return;
    };
    if kind == AtomKind::Erase {
        let started = std::time::Instant::now();
        let after = ctx.workspace.render_region_raw(&ctx.doc_id, before.bbox);
        ctx.time(Phase::Preview, started);
        let after = match after {
            Ok(after) => after,
            Err(error) => {
                set_nulls(response, format!("落笔后渲染失败：{error}"));
                return;
            }
        };
        let Some(evidence) = draw_evidence_compare_erase(&before, after) else {
            set_nulls(
                response,
                "取证比对失败（像素缓冲尺寸不符）：本次调用不提供取证字段".to_owned(),
            );
            return;
        };
        attach_fields(response, &evidence);
        response["evidence_note"] = json!(
            "erase 口径：painted/clipped/footprint 是实际擦除的像素（落笔前/后区域比较），不是笔触几何足迹；ink_mass 恒 0（erase 不产墨）"
        );
        return;
    }
    let mut keep = BTreeSet::new();
    keep.insert(object_id.to_owned());
    let started = std::time::Instant::now();
    let tile = ctx
        .workspace
        .render_layer_objects_subset(&ctx.doc_id, tile_bbox, layer_id, &keep);
    ctx.time(Phase::Preview, started);
    let tile = match tile {
        Ok(tile) => tile,
        Err(error) => {
            set_nulls(response, format!("单对象渲染失败：{error}"));
            return;
        }
    };
    let Some(evidence) = draw_evidence_compare(&before, tile, tile_bbox, (canvas_w, canvas_h))
    else {
        set_nulls(
            response,
            "取证比对失败（像素缓冲尺寸不符）：本次调用不提供取证字段".to_owned(),
        );
        return;
    };
    attach_fields(response, &evidence);
    if blend_non_normal {
        response["evidence_note"] = json!(
            "混合模式非 Normal：max_channel_delta 按 Normal 合成估算（tile 与落笔前像素 source-over 合成）；painted/footprint 是对象自身覆盖，与混合模式无关"
        );
    }
}

fn write_draw(ctx: &mut ToolContext<'_>, args: &Value, kind: AtomKind) -> Result<Value> {
    ctx.pending_label = optional_str(args, "label");
    ctx.pending_group_id = optional_str(args, "group_id");
    let layer_id = require_str(args, "layer_id")?;
    require_non_empty_points(args)?;
    let mut data = require_object(args, "data")?.clone();
    validate_colors(&data)?;
    validate_medium(&data)?;
    if kind == AtomKind::DrawShape {
        normalize_shape_bbox(&mut data);
        validate_shape_geometry(&data)?;
    }
    if kind == AtomKind::DrawStroke
        && matches!(
            layer_type_of(ctx, &layer_id),
            Ok(yanshi_core::LayerType::Vector)
        )
    {
        validate_vector_stroke_data(&layer_id, &data)?;
    }
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));

    let mut declared_type: Option<&'static str> = None;
    if kind == AtomKind::Fill {
        let region = data
            .get("region")
            .cloned()
            .or_else(|| data.get("bbox").cloned());
        let region = match region {
            Some(value) => value,
            None => {
                let document = ctx.workspace.document_mut(&ctx.doc_id)?;
                let (width, height) = (document.state().width, document.state().height);
                json!({"x": 0, "y": 0, "w": width, "h": height})
            }
        };
        let bbox = parse_bbox(&region).map_err(|_| {
            err_detail!(InvalidArgument, "fill 的 region 必须是 {x,y,w,h} 或 [x,y,w,h]")
        })?;
        let object = data.as_object_mut().expect("data 已是对象");
        object.remove("region");
        object.insert(
            "bbox".to_owned(),
            serde_json::to_value(bbox).unwrap_or(Value::Null),
        );
        declared_type = Some("shape");
    }

    if kind == AtomKind::Erase {
        let has_points = data
            .get("points")
            .and_then(Value::as_array)
            .is_some_and(|points| !points.is_empty());
        if !has_points {
            let Some(region) = data.get("region") else {
                return Err(err_detail!(InvalidArgument, "erase 需要 data.points（沿路径擦）或 data.region（矩形擦，{x,y,w,h} 或 [x,y,w,h]）；两者都没有 ⇒ 这一笔什么也不会擦掉 ✗"));
            };
            let size = data.get("size").and_then(Value::as_f64).unwrap_or(64.0);
            let points = region_erase_points(region, size)?;
            let object = data.as_object_mut().expect("data 已是对象");
            object.insert(
                "points".to_owned(),
                Value::Array(
                    points
                        .into_iter()
                        .map(|(x, y)| json!([x, y]))
                        .collect::<Vec<_>>(),
                ),
            );
            object.insert("size".to_owned(), json!(size));
            object.entry("hardness").or_insert_with(|| json!(1.0));
        }
    }

    let blend_non_normal = data
        .get("blend_mode")
        .and_then(Value::as_str)
        .is_some_and(|mode| mode != "normal");
    let evidence_layer_id = layer_id.clone();
    let evidence_object_id = object_id.clone();
    let (evidence_before, evidence_skip) = draw_evidence_capture(ctx, &data, kind);

    let mut payload = json!({
        "object_id": object_id,
        "layer_id": layer_id,
        "data": data,
    });
    if let Some(declared) = declared_type {
        payload["type"] = json!(declared);
    }
    let result = ctx.commit(kind, payload)?;
    let region = region_of(&result);
    let mut response = finish_mutation(ctx, &result, region)?;
    attach_draw_evidence(
        &mut response,
        ctx,
        &result,
        kind,
        &evidence_layer_id,
        &evidence_object_id,
        blend_non_normal,
        evidence_before,
        evidence_skip,
    );
    Ok(response)
}

/// 矩形区域 ⇒ 蛇形盖章点列（`erase` 的 `data.region` 写法用）。
fn region_erase_points(region: &Value, size: f64) -> Result<Vec<(f64, f64)>> {
    let bbox = parse_bbox(region).map_err(|_| {
        err_detail!(InvalidArgument, "erase 的 data.region 必须是 {x,y,w,h} 或 [x,y,w,h]")
    })?;
    let step = (size / 2.0).max(1.0);
    let cols = (bbox.w / step).floor() as i64 + 1;
    let rows = (bbox.h / step).floor() as i64 + 1;
    const MAX_STAMPS: i64 = 40_000;
    if cols * rows > MAX_STAMPS {
        return Err(err_detail!(InvalidArgument, format!("erase 的 region {}×{} 在 size {size} 下需要 {} 个盖章，超过上限 {MAX_STAMPS} ⇒ 把 data.size 调大（间距 = size/2 ⇒ 点数按 1/size² 下降）或分几次擦 ✓", bbox.w, bbox.h, cols * rows)));
    }
    let mut out = Vec::with_capacity((cols * rows) as usize);
    for row in 0..rows {
        let y = bbox.y + row as f64 * step;
        for col in 0..cols {
            let col = if row % 2 == 0 { col } else { cols - 1 - col };
            out.push((bbox.x + col as f64 * step, y));
        }
    }
    Ok(out)
}

/// stroke_path 的压感剖面（与工具参数 `pressure_profile` 一一对应）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StrokePressureProfile {
    /// 全程恒定 `pressure_max`。
    Constant,
    /// 双端 smoothstep 斜坡 + 中段满压（模拟真笔起收）。
    Simulate,
}

/// stroke_path 的烘焙计划：一串待落笔的笔触（每笔一个子路径）。
struct StrokePathPlan {
    /// 每笔的点列：`[x, y, pressure, time_ms]`。
    strokes: Vec<Vec<[f64; 4]>>,
    /// 总长为 0 被跳过的子路径数（计数进返回值报告，不静默）。
    skipped_subpaths: usize,
    /// 全部成笔子路径的弧长合计。
    length_total: f64,
}

fn profile_smoothstep(tau: f64) -> f64 {
    let tau = tau.clamp(0.0, 1.0);
    tau * tau * (3.0 - 2.0 * tau)
}

/// 纯函数：subpaths → 烘焙计划（详细设计 §5.2）。
fn plan_stroke_path(
    subpaths: &[yanshi_render::path::Subpath],
    size: f64,
    profile: StrokePressureProfile,
    pressure_max: f64,
    ramp_ratio: f64,
    virtual_speed: f64,
) -> StrokePathPlan {
    use yanshi_render::path::{
        flatten_subpath, polyline_length, resample_by_arclength, FLATTEN_TOL,
    };
    let step = (0.20 * size).max(1.0);
    let mut plan = StrokePathPlan {
        strokes: Vec::new(),
        skipped_subpaths: 0,
        length_total: 0.0,
    };
    for sub in subpaths {
        let flat = flatten_subpath(sub, FLATTEN_TOL);
        let total = polyline_length(&flat);
        if total <= 0.0 {
            plan.skipped_subpaths += 1;
            continue;
        }
        let samples = resample_by_arclength(&flat, step);
        let points: Vec<[f64; 4]> = samples
            .iter()
            .map(|&(x, y, s)| {
                let u = s / total;
                let pressure = match profile {
                    StrokePressureProfile::Constant => pressure_max,
                    StrokePressureProfile::Simulate => {
                        if ramp_ratio <= 0.0 {
                            pressure_max
                        } else if u < ramp_ratio {
                            pressure_max * profile_smoothstep(u / ramp_ratio)
                        } else if u > 1.0 - ramp_ratio {
                            pressure_max * profile_smoothstep((1.0 - u) / ramp_ratio)
                        } else {
                            pressure_max
                        }
                    }
                };
                [x, y, pressure, (s / virtual_speed).round()]
            })
            .collect();
        plan.length_total += total;
        plan.strokes.push(points);
    }
    plan
}

/// `path_guide` 解析结果（二期曲线尺吸附）：引导子路径在规范容差下展平的
struct PathGuideSpec {
    polylines: Vec<Vec<(f64, f64)>>,
    radius: f64,
}

/// `path_guide` 参数解析（二期曲线尺吸附；brush_stroke / smart_edge_soften 共用）。
fn resolve_path_guide(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Option<PathGuideSpec>> {
    let Some(guide) = args.get("path_guide") else {
        return Ok(None);
    };
    let invalid = |message: String| {
        err_detail!(InvalidArgument, message)
    };
    let Some(guide) = guide.as_object() else {
        return Err(invalid(
            "path_guide 必须是对象 {object_id|subpaths, snap_radius}".to_owned(),
        ));
    };
    let radius = guide
        .get("snap_radius")
        .and_then(Value::as_f64)
        .ok_or_else(|| invalid("path_guide.snap_radius 必填（吸附半径，像素）".to_owned()))?;
    if !radius.is_finite() || radius <= 0.0 {
        return Err(invalid(format!(
            "path_guide.snap_radius 必须 > 0，得到 {radius}"
        )));
    }
    let ref_id = guide.get("object_id").and_then(Value::as_str);
    let inline = guide.get("subpaths");
    let subpaths: Vec<yanshi_render::path::Subpath> = match (ref_id, inline) {
        (Some(_), Some(_)) => {
            return Err(invalid(
                "path_guide.object_id 与 path_guide.subpaths 只能给一个（二选一）".to_owned(),
            ));
        }
        (None, None) => {
            return Err(invalid(
                "path_guide 必须给 object_id（引用已有 path 形状）或 subpaths（内联路径）之一"
                    .to_owned(),
            ));
        }
        (Some(object_id), None) => {
            let state = document_state(ctx)?;
            let Some(object) = state.objects.get(object_id) else {
                return Err(invalid(format!(
                    "path_guide.object_id 引用的对象不存在：{object_id}"
                )));
            };
            if object.deleted_by.is_some() {
                return Err(invalid(format!(
                    "path_guide.object_id 引用的对象已被删除：{object_id}"
                )));
            }
            match yanshi_render::object::parse_object(object) {
                yanshi_render::object::Primitive::Shape {
                    kind: yanshi_render::object::ShapeKind::Path,
                    subpaths,
                    ..
                } => subpaths,
                _ => {
                    return Err(invalid(format!(
                        "path_guide.object_id 引用的对象 {object_id} 不是 path 形状"
                    )));
                }
            }
        }
        (None, Some(subpaths_value)) => {
            let wrapper = json!({ "subpaths": subpaths_value });
            match yanshi_render::object::parse_path_subpaths(&wrapper) {
                Ok(parsed) => parsed.subpaths,
                Err(reason) => {
                    return Err(invalid(format!("path_guide.subpaths 非法：{reason}")));
                }
            }
        }
    };
    let polylines: Vec<Vec<(f64, f64)>> = subpaths
        .iter()
        .map(|sub| yanshi_render::path::flatten_subpath(sub, yanshi_render::path::FLATTEN_TOL))
        .collect();
    Ok(Some(PathGuideSpec { polylines, radius }))
}

/// 把 `path_guide` 吸附施加到 (x, y) 点列（权重公式在
fn apply_path_guide_xy(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    points: Vec<(f64, f64)>,
) -> Result<Vec<(f64, f64)>> {
    let Some(guide) = resolve_path_guide(ctx, args)? else {
        return Ok(points);
    };
    Ok(yanshi_render::path::snap_points_to_polylines(
        &points,
        &guide.polylines,
        guide.radius,
    ))
}

/// **沿路径描边 `stroke_path`**（曲线/路径一期 §5）：把 path 形状（或内联 subpaths）
fn write_stroke_path(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let invalid = |message: String| {
        err_detail!(InvalidArgument, message)
    };
    let ref_id = optional_str(args, "path_object_id");
    let inline = args.get("subpaths");
    let d_str = optional_str(args, "d");
    let source_count = usize::from(ref_id.is_some())
        + usize::from(inline.is_some())
        + usize::from(d_str.is_some());
    if source_count > 1 {
        return Err(invalid(
            "path_object_id / subpaths / d 只能给一个（三选一）".to_owned(),
        ));
    }
    if source_count == 0 {
        return Err(invalid(
            "必须给 path_object_id（引用已有 path 形状）、subpaths（内联路径）或 d（SVG 路径字符串）之一"
                .to_owned(),
        ));
    }
    let profile = match optional_str(args, "pressure_profile").as_deref() {
        None | Some("simulate_pressure") => StrokePressureProfile::Simulate,
        Some("constant") => StrokePressureProfile::Constant,
        Some(other) => {
            return Err(invalid(format!(
                "pressure_profile 只认 constant / simulate_pressure，得到 {other}"
            )));
        }
    };
    let pressure_max = args
        .get("pressure_max")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    if !(0.0..=1.0).contains(&pressure_max) {
        return Err(invalid(format!(
            "pressure_max 必须在 0..1，得到 {pressure_max}"
        )));
    }
    let ramp_ratio = args
        .get("ramp_ratio")
        .and_then(Value::as_f64)
        .unwrap_or(0.25);
    if !(0.0..=0.5).contains(&ramp_ratio) {
        return Err(invalid(format!(
            "ramp_ratio 必须在 0..0.5，得到 {ramp_ratio}"
        )));
    }
    let virtual_speed = args
        .get("virtual_speed")
        .and_then(Value::as_f64)
        .unwrap_or(0.5);
    if !virtual_speed.is_finite() || virtual_speed <= 0.0 {
        return Err(invalid(format!(
            "virtual_speed 必须 > 0，得到 {virtual_speed}"
        )));
    }
    let subpaths: Vec<yanshi_render::path::Subpath> = if let Some(d) = &d_str {
        let subpaths_json =
            parse_svg_d(d).map_err(|reason| invalid(format!("d 非法：{reason}")))?;
        let wrapper = json!({ "subpaths": subpaths_json });
        match yanshi_render::object::parse_path_subpaths(&wrapper) {
            Ok(parsed) => parsed.subpaths,
            Err(reason) => return Err(invalid(format!("d 非法：{reason}"))),
        }
    } else if let Some(object_id) = &ref_id {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id) else {
            return Err(invalid(format!(
                "找不到 path_object_id 引用的对象：{object_id}"
            )));
        };
        match yanshi_render::object::parse_object(object) {
            yanshi_render::object::Primitive::Shape {
                kind: yanshi_render::object::ShapeKind::Path,
                subpaths,
                ..
            } => subpaths,
            _ => {
                return Err(invalid(format!(
                    "对象 {object_id} 不是 path 形状（需要 draw_shape 建的 kind=path 对象）"
                )));
            }
        }
    } else {
        let wrapper = json!({ "subpaths": inline.cloned().unwrap_or(Value::Null) });
        match yanshi_render::object::parse_path_subpaths(&wrapper) {
            Ok(parsed) => parsed.subpaths,
            Err(reason) => return Err(invalid(format!("subpaths 非法：{reason}"))),
        }
    };
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(10.0);
    let plan = plan_stroke_path(
        &subpaths,
        size,
        profile,
        pressure_max,
        ramp_ratio,
        virtual_speed,
    );
    let mut base = args_object(args)?.clone();
    for key in [
        "path_object_id",
        "subpaths",
        "d",
        "pressure_profile",
        "pressure_max",
        "ramp_ratio",
        "virtual_speed",
    ] {
        base.remove(key);
    }
    base.insert("humanize".to_owned(), json!(false));
    let mut points_total = 0usize;
    for stroke in &plan.strokes {
        let mut stroke_args = base.clone();
        stroke_args.insert("points".to_owned(), json!(stroke));
        write_brush_stroke(ctx, &Value::Object(stroke_args))?;
        points_total += stroke.len();
    }
    Ok(json!({
        "ok": true,
        "strokes": plan.strokes.len(),
        "points_total": points_total,
        "skipped_subpaths": plan.skipped_subpaths,
        "length_total": plan.length_total,
    }))
}

const OBJECT_PATCH_KEYS: [&str; 7] = [
    "visible", "enabled", "locked", "z_index", "layer_id", "metadata", "type",
];

/// 通用「替换对象数据」✓ —— 设计把"修改对象内容"交给 `supersede`（5.2 修改类 ✓），
fn write_replace_object_data(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let data = require_object(args, "data")?.clone();
    if !data.is_object() {
        return Err(err_detail!(InvalidArgument, "data 必须是对象"));
    }
    let mut payload = json!({"object_id": object_id, "data": data});
    if let Some(declared) = optional_str(args, "type") {
        payload["type"] = json!(declared);
    }
    let result = ctx.commit(AtomKind::Supersede, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

fn write_update_object(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let patch = require_object(args, "patch")?.clone();
    let patch = patch.as_object().ok_or_else(|| missing("patch"))?;
    let mut atoms = Vec::new();
    for key in OBJECT_PATCH_KEYS {
        if let Some(value) = patch.get(key) {
            atoms.push(Atom::new(
                AtomKind::SetProperty,
                ctx.actor.clone(),
                ctx.session.clone(),
                json!({"object_id": object_id, "key": key, "value": value}),
            ));
        }
    }
    if atoms.is_empty() {
        return Err(err_detail!(InvalidArgument, "patch 中没有可修改的对象属性；改笔用 update_stroke"));
    }
    let changeset = Changeset::new_id();
    let results = ctx.commit_changeset(atoms, changeset.clone())?;
    let responses: Vec<Value> = results
        .iter()
        .map(|result| commit_response(result, None, None, Vec::new()))
        .collect();
    Ok(json!({
        "changeset_id": changeset,
        "atoms": responses,
        "count": results.len(),
        "head": results.last().map(|result| result.head_seq),
    }))
}

/// **`update_stroke` 的类型闸门** ✓ —— 只放行**由笔刷渲染**的对象 ✓（`stroke` / `path` ✓）。
fn ensure_stroke_restylable(kind: ObjectType, object_id: &str) -> Result<()> {
    let otherwise = match kind {
        ObjectType::Stroke | ObjectType::Path => return Ok(()),
        ObjectType::RasterPatch => {
            "是 raster_patch，而且**它没有留下来源参数**（不是用画笔画的 ⇒ 例如导入的图 / 介质笔触 / 渐变）\
             ⇒ 颜色已经烘进像素，无法反推它是怎么画出来的。要换色请**撤销后用想要的颜色重画一笔**"
        }
        ObjectType::Shape => "是 shape：颜色请用 replace_object_data 改 data.color",
        ObjectType::Text => "是 text：内容与颜色请用 replace_object_data 改 data",
        ObjectType::Group => "是 group：组自己不出像素 ⇒ 请改**成员对象**",
        ObjectType::Instance => {
            "是 instance：画面来自 master ⇒ 请改 **master**，或先 detach_instance"
        }
        ObjectType::Adjustment => "是 adjustment：参数在 data.params ⇒ 请用 update_adjustment",
        ObjectType::Filter => "是 filter：参数在 data.params ⇒ 请用 update_filter",
        ObjectType::Retouch | ObjectType::Liquify => {
            "是修图对象（retouch / liquify）：没有可改的笔迹数据 ⇒ 请用对应工具重做"
        }
    };
    Err(err_detail!(InvalidArgument, format!("update_stroke 只作用于笔迹（stroke）与路径（path）；对象 {object_id} {otherwise}"))
    .with_object(object_id.to_owned()))
}

/// **把一条"烘好的"画笔笔触按来源重跑一遍** ✓ —— `update_stroke` 换色**真能生效**的地方 ✓。
fn restyle_baked_brush_stroke(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    object_id: &str,
    layer_id: &str,
    data: &Value,
) -> Result<Value> {
    let refuse = |why: String| {
        Err(
            err_detail!(InvalidArgument, why)
                .with_object(object_id.to_owned()),
        )
    };
    let Some(source) = data.get("source") else {
        return refuse(format!(
            "对象 {object_id} 是光栅补丁，且**没有留下来源参数** ⇒ 颜色已经烘进像素、无法反推画法 ✓；             要换色请**撤销后用想要的颜色重画一笔** ✓"
        ));
    };
    let kind = source.get("kind").and_then(Value::as_str).unwrap_or("");
    if kind != "brush" {
        let what = if kind.is_empty() { "未知" } else { kind };
        return refuse(format!(
            "对象 {object_id} 的来源是「{what}」⇒ 这一步只支持**画笔（brush）**画的笔触 ✓；             它的颜色请用它自己的工具重画 ✓（例如 medium_stroke 的 color ✓）"
        ));
    }
    let core = args.get("core").and_then(Value::as_object);
    if let Some(core) = core {
        for key in core.keys() {
            if key != "color"
                && key != "color_to"
                && key != "color_space"
                && key != "size"
                && key != "opacity"
                && key != "hardness"
            {
                return refuse(format!(
                    "画笔笔触的重跑只认 color / color_to / color_space / size / opacity / hardness ✓（收到 {key} ✗）——                      其它项（点列 / 混合模式…）请撤销后重画一笔 ✓"
                ));
            }
        }
    }
    let brush = source
        .get("brush")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            err_detail!(InvalidArgument, format!("对象 {object_id} 的来源里没有 brush"))
        })?
        .to_owned();
    let size = core
        .and_then(|core| core.get("size"))
        .and_then(Value::as_f64)
        .or_else(|| source.get("size").and_then(Value::as_f64));
    let color_to = core
        .and_then(|core| core.get("color_to"))
        .cloned()
        .or_else(|| source.get("color_to").cloned())
        .filter(|value| !value.is_null());
    let opacity = core
        .and_then(|core| core.get("opacity"))
        .and_then(Value::as_f64)
        .or_else(|| source.get("opacity").and_then(Value::as_f64));
    let hardness = core
        .and_then(|core| core.get("hardness"))
        .and_then(Value::as_f64)
        .or_else(|| source.get("hardness").and_then(Value::as_f64));
    let color = core
        .and_then(|core| core.get("color"))
        .cloned()
        .or_else(|| source.get("color").cloned())
        .filter(|value| !value.is_null());
    let (_, probe) = load_brush(ctx.workspace, &brush)?;
    if brush_reads_the_canvas(&probe) {
        return refuse(format!(
            "笔刷「{brush}」会**读画布**（涂抹 / colorize 一类 ✓）⇒ 它的结果取决于**底下当时是什么** ✓；             而现在底下已经有这一笔了 ✗ ⇒ 重跑会把它自己再抹一遍 ✓。             要换色请**撤销后用新颜色重画一笔** ✓"
        ));
    }
    let explicit_space = match core.and_then(|core| core.get("color_space")) {
        Some(value) => color_space_from_value(Some(value))?,
        None => None,
    };
    let mut merged_source = source.clone();
    merged_source["color"] = color.clone().unwrap_or(Value::Null);
    merged_source["color_to"] = color_to.clone().unwrap_or(Value::Null);
    merged_source["size"] = size.map(|value| json!(value)).unwrap_or(Value::Null);
    merged_source["opacity"] = opacity.map(|value| json!(value)).unwrap_or(Value::Null);
    merged_source["hardness"] = hardness.map(|value| json!(value)).unwrap_or(Value::Null);
    merged_source["color_space"] = match explicit_space {
        Some(yanshi_render::color::ColorSpace::Srgb) => json!("srgb"),
        Some(yanshi_render::color::ColorSpace::Linear) => json!("linear"),
        None => source.get("color_space").cloned().unwrap_or(Value::Null),
    };
    let paint = replay_brush_paint(ctx, &merged_source)?;
    let hash = ctx.workspace.store().put(&paint.rgba)?;
    let mut new_data = data.clone();
    new_data["bitmap"] = json!({
        "blob_hash": hash.to_string(),
        "size": paint.rgba.len(),
        "mime_type": "image/x-yanshi-raw",
    });
    new_data["region"] = json!({"x": paint.x0, "y": paint.y0, "w": paint.width, "h": paint.height});
    new_data["width"] = json!(paint.width);
    new_data["height"] = json!(paint.height);
    if let Some(value) = color.as_ref() {
        new_data["color"] = value.clone();
    }
    if let Some(value) = size {
        new_data["size"] = json!(value);
    }
    new_data["source"] = merged_source;
    if let Some(value) = opacity {
        new_data["opacity"] = json!(value);
    }
    if let Some(value) = hardness {
        new_data["hardness"] = json!(value);
    }
    let payload = json!({
        "object_id": object_id,
        "layer_id": layer_id,
        "data": new_data,
    });
    let result = ctx.commit(AtomKind::Supersede, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

fn write_update_stroke(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    if let Some(core) = args.get("core").and_then(Value::as_object) {
        let _ = color_space_from_value(core.get("color_space"))?;
    }
    let state = document_state(ctx)?;
    let object = state.objects.get(&object_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在"))
        .with_object(object_id.clone())
    })?;
    if object.object_type == ObjectType::RasterPatch {
        let layer_id = object.layer_id.clone();
        let data = object.data.clone();
        return restyle_baked_brush_stroke(ctx, args, &object_id, &layer_id, &data);
    }
    ensure_stroke_restylable(object.object_type, &object_id)?;
    let mut data = object.data.clone();
    if !data.is_object() {
        data = json!({});
    }
    if let Some(core) = args.get("core").and_then(Value::as_object) {
        for (key, value) in core {
            data[key] = value.clone();
        }
    }
    if let Some(preset) = optional_str(args, "preset") {
        data["preset"] = json!(preset);
    }
    if let Some(advanced) = args.get("advanced") {
        data["advanced"] = advanced.clone();
    }
    if args.get("core").is_none() && args.get("preset").is_none() && args.get("advanced").is_none()
    {
        return Err(err_detail!(InvalidArgument, "update_stroke 需要 core / preset / advanced 至少一项"));
    }
    validate_colors(&data)?;
    let layer_id = object.layer_id.clone();
    let payload = json!({
        "object_id": object_id,
        "layer_id": layer_id,
        "data": data,
    });
    let result = ctx.commit(AtomKind::Supersede, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

/// 组对象的成员列表 ✓（不存在的组返回 `None` ✓，让调用方给出准确错误 ✓）。
fn group_members(ctx: &mut ToolContext<'_>, group_id: &str) -> Option<Vec<String>> {
    let state = document_state(ctx).ok()?;
    let object = state.objects.get(group_id)?;
    if object.object_type != yanshi_core::ObjectType::Group {
        return None;
    }
    Some(
        object
            .data
            .get("members")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// 校验组与成员 ✓（**本片边界**：成员必须存在 ✓、且**不能是组** ✗）。
fn check_group_members(ctx: &mut ToolContext<'_>, group_id: &str) -> Result<()> {
    let state = document_state(ctx)?;
    if state.objects.get(group_id).map(|object| object.object_type)
        != Some(yanshi_core::ObjectType::Group)
    {
        return Err(err_detail!(ReferenceNotFound, format!("组 {group_id} 不存在（或不是对象组）")));
    }
    Ok(())
}

/// 创建实例 ✓（设计 9.4 ✓；`resolve_object` 见 `fold.rs` 与 `render.rs` ✓）。
fn read_get_dependency_graph(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let state = document_state(ctx)?;
    if !state.objects.contains_key(object_id.as_str()) {
        return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
    }
    let dependents = yanshi_render::dirty::dependents_of(&state, &object_id);
    let mut references: Vec<String> = Vec::new();
    let mut cursor = object_id.clone();
    for _ in 0..64 {
        let next = state
            .objects
            .get(&cursor)
            .and_then(|object| object.data.get("master_ref"))
            .and_then(|master_ref| master_ref.get("object_id"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        match next {
            Some(master) => {
                references.push(master.clone());
                cursor = master;
            }
            None => break,
        }
    }
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "dependents": dependents,
        "references": references,
    }))
}

/// **设置实例的同步策略** ✓（设计 9.4 `update_sync_policy` ✓）。
fn write_update_sync_policy(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let instance_id = require_str(args, "instance_id")?;
    let policy = require_str(args, "policy")?;
    if policy != "all" && policy != "none" {
        return Err(err_detail!(InvalidArgument, format!("本片只支持 policy: all 或 none（收到 {policy}）—— partial 需要设计 9.3 的依赖图传播")));
    }
    {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(instance_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("实例 {instance_id} 不存在")));
        };
        if object.object_type != yanshi_core::ObjectType::Instance {
            return Err(err_detail!(InvalidArgument, format!("{instance_id} 不是实例")));
        }
    }
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"object_id": instance_id, "key": "sync_policy", "value": policy}),
    )?;
    Ok(json!({"ok": true, "instance_id": instance_id, "policy": policy, "head": result.head_seq}))
}

/// **设置实例的覆盖变换** ✓（设计 9.4 `update_override` ✓）。
fn write_update_override(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let instance_id = require_str(args, "instance_id")?;
    {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(instance_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("实例 {instance_id} 不存在")));
        };
        if object.object_type != yanshi_core::ObjectType::Instance {
            return Err(err_detail!(InvalidArgument, format!("{instance_id} 不是实例")));
        }
    }
    let value = match args.get("transform") {
        Some(transform) if !transform.is_null() => json!({ "transform": transform }),
        _ => json!(null),
    };
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"object_id": instance_id, "key": "override", "value": value}),
    )?;
    Ok(json!({"ok": true, "instance_id": instance_id, "override": value, "head": result.head_seq}))
}

/// **脱离实例** ✓（设计 9.4 `detach_instance` ✓）：把它变成**独立对象** ✓ ——
fn write_detach_instance(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let instance_id = require_str(args, "instance_id")?;
    let new_id = args
        .get("object_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("detached_{}", yanshi_core::Ulid::new().encode()));
    let (layer_id, master_data, transform) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(instance_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("实例 {instance_id} 不存在")));
        };
        if object.object_type != yanshi_core::ObjectType::Instance {
            return Err(err_detail!(InvalidArgument, format!("{instance_id} 不是实例")));
        }
        let layer_id = object.layer_id.clone();
        let master_id = object
            .data
            .get("master_ref")
            .and_then(|master_ref| master_ref.get("object_id"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err_detail!(InvalidArgument, "实例缺少 master_ref.object_id".to_owned())
            })?;
        let Some(master) = state.objects.get(master_id) else {
            return Err(err_detail!(ReferenceNotFound, format!("master {master_id} 不存在，无法脱离")));
        };
        if master.is_deleted() {
            return Err(err_detail!(PreconditionFailed, format!("master {master_id} 已被删除，无法脱离")));
        }
        let local = object
            .data
            .get("master_ref")
            .and_then(|master_ref| master_ref.get("local_transform"))
            .map(transform_from_json)
            .unwrap_or(yanshi_core::Transform::IDENTITY);
        let composed = compose_transforms(
            &object.transform,
            &compose_transforms(&local, &master.transform),
        );
        (layer_id, master.data.clone(), composed)
    };
    let changeset = yanshi_core::Changeset::new_id();
    let previous_changeset = ctx.changeset.replace(changeset.clone());
    let created = ctx.commit(
        AtomKind::CreateObject,
        json!({
            "object_id": new_id,
            "layer_id": layer_id,
            "type": master_data.get("type").cloned().unwrap_or(json!("shape")),
            "data": master_data,
            "transform": {"matrix": transform.matrix, "pivot": transform.pivot},
        }),
    );
    let removed = created
        .as_ref()
        .ok()
        .map(|_| ctx.commit(AtomKind::Tombstone, json!({ "object_id": instance_id })));
    ctx.changeset = previous_changeset;
    let created = created?;
    let removed = removed.expect("创建成功后才提交 tombstone")?;
    Ok(json!({
        "ok": true,
        "detached_id": new_id,
        "removed_instance": instance_id,
        "changeset_id": changeset,
        "head": removed.head_seq,
        "created_head": created.head_seq,
    }))
}

/// **改写实例指向的 master** ✓（设计 9.4 `link_to_master` ✓）。
fn write_link_to_master(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let instance_id = require_str(args, "instance_id")?;
    let master_id = require_str(args, "master_id")?;
    {
        let state = document_state(ctx)?;
        let Some(instance) = state.objects.get(instance_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("实例 {instance_id} 不存在")));
        };
        if instance.object_type != yanshi_core::ObjectType::Instance {
            return Err(err_detail!(InvalidArgument, format!("{instance_id} 不是实例")));
        }
        if !state.objects.contains_key(master_id.as_str()) {
            return Err(err_detail!(ReferenceNotFound, format!("master {master_id} 不存在")));
        }
    }
    let local_transform = {
        let state = document_state(ctx)?;
        state
            .objects
            .get(instance_id.as_str())
            .and_then(|object| object.data.get("master_ref"))
            .and_then(|master_ref| master_ref.get("local_transform"))
            .cloned()
            .unwrap_or_else(
                || json!({"matrix": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "pivot": [0.0, 0.0]}),
            )
    };
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({
            "object_id": instance_id,
            "key": "master_ref",
            "value": {"object_id": master_id, "local_transform": local_transform},
        }),
    )?;
    Ok(
        json!({"ok": true, "instance_id": instance_id, "master_id": master_id, "head": result.head_seq}),
    )
}

/// **查看实例解析结果** ✓（设计 9.2 ✓）—— 让"解析"这件事**可观测** ✓，
fn read_get_resolved_state(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let (object_type, master_id, local_transform) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
        };
        (
            object.object_type,
            object
                .data
                .get("master_ref")
                .and_then(|master_ref| master_ref.get("object_id"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            object
                .data
                .get("master_ref")
                .and_then(|master_ref| master_ref.get("local_transform"))
                .cloned(),
        )
    };
    let bbox = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
        };
        yanshi_render::object::object_bbox_in(&state, object)
    };
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "type": format!("{object_type:?}").to_lowercase(),
        "is_instance": object_type == yanshi_core::ObjectType::Instance,
        "master_id": master_id,
        "local_transform": local_transform,
        "bbox": bbox.map(|bbox| json!([bbox.x, bbox.y, bbox.w, bbox.h])),
    }))
}

/// `{matrix, pivot}` → [`Transform`] ✓（与 `yanshi-render` 的同名逻辑一致 ✓）。
fn transform_from_json(value: &Value) -> yanshi_core::Transform {
    let mut transform = yanshi_core::Transform::IDENTITY;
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

/// 仿射合成 ✓：`outer ∘ inner`（先用 inner 再用 outer ✓），`pivot` 先折进矩阵 ✓。
fn compose_transforms(
    outer: &yanshi_core::Transform,
    inner: &yanshi_core::Transform,
) -> yanshi_core::Transform {
    let flatten = |transform: &yanshi_core::Transform| -> [f64; 6] {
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
    };
    let a = flatten(outer);
    let b = flatten(inner);
    let mut matrix = [0.0f64; 6];
    matrix[0] = a[0] * b[0] + a[2] * b[1];
    matrix[1] = a[1] * b[0] + a[3] * b[1];
    matrix[2] = a[0] * b[2] + a[2] * b[3];
    matrix[3] = a[1] * b[2] + a[3] * b[3];
    matrix[4] = a[0] * b[4] + a[2] * b[5] + a[4];
    matrix[5] = a[1] * b[4] + a[3] * b[5] + a[5];
    yanshi_core::Transform {
        matrix,
        pivot: [0.0, 0.0],
    }
}

fn write_create_instance(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let instance_id = require_str(args, "instance_id")?;
    let layer_id = require_str(args, "layer_id")?;
    let master_id = require_str(args, "master_id")?;
    if let Some(override_value) = args.get("override") {
        if !override_value.is_null() {
            return Err(err_detail!(InvalidArgument, "本片不支持 instance.override（需要设计 9.3 的缓存与依赖图传播）".to_owned()));
        }
    }
    if let Some(policy) = args.get("sync_policy").and_then(Value::as_str) {
        if policy != "all" {
            return Err(err_detail!(InvalidArgument, format!("本片只支持 sync_policy: all（收到 {policy}）—— 需要设计 9.3 的依赖图传播")));
        }
    }
    {
        let state = document_state(ctx)?;
        if !state.objects.contains_key(master_id.as_str()) {
            return Err(err_detail!(ReferenceNotFound, format!("master {master_id} 不存在")));
        }
    }
    let local_transform = args
        .get("local_transform")
        .cloned()
        .unwrap_or_else(|| json!({"matrix": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "pivot": [0.0, 0.0]}));
    let result = ctx.commit(
        AtomKind::CreateObject,
        json!({
            "object_id": instance_id,
            "layer_id": layer_id,
            "type": "instance",
            "data": {
                "master_ref": {"object_id": master_id, "local_transform": local_transform},
                "sync_policy": "all",
            },
        }),
    )?;
    Ok(
        json!({"ok": true, "instance_id": instance_id, "master_id": master_id, "head": result.head_seq}),
    )
}

fn write_create_group(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let group_id = require_str(args, "group_id")?;
    let layer_id = require_str(args, "layer_id")?;
    let members: Vec<String> = args
        .get("members")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    {
        let state = document_state(ctx)?;
        for member in &members {
            let Some(object) = state.objects.get(member) else {
                return Err(err_detail!(ReferenceNotFound, format!("组成员 {member} 不存在")));
            };
            if object.object_type == yanshi_core::ObjectType::Group {
                return Err(err_detail!(InvalidArgument, format!("本片不支持组嵌套（{member} 也是组）—— 需要设计 9.2 的派生解析")));
            }
        }
    }
    let result = ctx.commit(
        AtomKind::CreateObject,
        json!({
            "object_id": group_id,
            "layer_id": layer_id,
            "type": "group",
            "data": {
                "members": members,
                "group_transform": {"matrix": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "pivot": [0.0, 0.0]},
            },
        }),
    )?;
    Ok(json!({"ok": true, "group_id": group_id, "members": members, "head": result.head_seq}))
}

fn write_add_to_group(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let group_id = require_str(args, "group_id")?;
    let object_id = require_str(args, "object_id")?;
    check_group_members(ctx, group_id.as_str())?;
    let mut members = group_members(ctx, group_id.as_str()).unwrap_or_default();
    {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
        };
        if object.object_type == yanshi_core::ObjectType::Group {
            return Err(err_detail!(InvalidArgument, "本片不支持组嵌套（需要设计 9.2 的派生解析）".to_owned()));
        }
    }
    if !members.iter().any(|member| member == &object_id) {
        members.push(object_id.to_owned());
    }
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"object_id": group_id, "key": "members", "value": members}),
    )?;
    Ok(json!({"ok": true, "group_id": group_id, "members": members, "head": result.head_seq}))
}

fn write_remove_from_group(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let group_id = require_str(args, "group_id")?;
    let object_id = require_str(args, "object_id")?;
    check_group_members(ctx, group_id.as_str())?;
    let mut members = group_members(ctx, group_id.as_str()).unwrap_or_default();
    members.retain(|member| member != &object_id);
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"object_id": group_id, "key": "members", "value": members}),
    )?;
    Ok(json!({"ok": true, "group_id": group_id, "members": members, "head": result.head_seq}))
}

fn write_set_group_transform(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let group_id = require_str(args, "group_id")?;
    check_group_members(ctx, group_id.as_str())?;
    let delta = args.get("delta").cloned().unwrap_or(Value::Null);
    let (Some(dx), Some(dy)) = (
        delta.get("dx").and_then(Value::as_f64),
        delta.get("dy").and_then(Value::as_f64),
    ) else {
        return Err(err_detail!(InvalidArgument, "set_group_transform 需要 {delta: {dx, dy}}（本片只支持平移；一般仿射与嵌套组尚未实现）" .to_owned()));
    };
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"object_id": group_id, "key": "group_transform", "value": {"dx": dx, "dy": dy}}),
    )?;
    Ok(
        json!({"ok": true, "group_id": group_id, "delta": {"dx": dx, "dy": dy}, "head": result.head_seq}),
    )
}

/// 取路径节点的坐标 ✓（`nodes` 的每一项是 `{x, y, in, out}` ✓）。
fn normalize_dir(dx: f64, dy: f64) -> (f64, f64) {
    let length = (dx * dx + dy * dy).sqrt();
    if length <= 1e-12 {
        (0.0, 0.0)
    } else {
        (dx / length, dy / length)
    }
}

fn point_xy(point: &Value) -> (f64, f64) {
    if let Some(pair) = point.as_array() {
        return (
            pair.first().and_then(Value::as_f64).unwrap_or(0.0),
            pair.get(1).and_then(Value::as_f64).unwrap_or(0.0),
        );
    }
    (
        point.get("x").and_then(Value::as_f64).unwrap_or(0.0),
        point.get("y").and_then(Value::as_f64).unwrap_or(0.0),
    )
}

fn node_xy(node: &Value) -> (f64, f64) {
    (
        node.get("x").and_then(Value::as_f64).unwrap_or(0.0),
        node.get("y").and_then(Value::as_f64).unwrap_or(0.0),
    )
}

/// **在节点下标处切开一条路径** ✓（设计 792 的 `split` ✓）。
fn write_path_split(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let at = args.get("at").and_then(Value::as_u64).ok_or_else(|| {
        err_detail!(InvalidArgument, "split 需要 at（切开处的节点下标）".to_owned())
    })? as usize;
    let right_id = args
        .get("right_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("path_{}", yanshi_core::Ulid::new().encode()));
    let (layer_id, data, nodes, closed) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
        };
        if object.object_type != yanshi_core::ObjectType::Path {
            return Err(err_detail!(InvalidArgument, format!("{object_id} 不是路径（split 作用于路径的节点）")));
        }
        let nodes: Vec<Value> = object
            .data
            .get("nodes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let closed = object
            .data
            .get("closed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        (object.layer_id.clone(), object.data.clone(), nodes, closed)
    };
    if closed {
        return Err(err_detail!(InvalidArgument, "split 不支持闭合路径：闭合环在一个节点处切不开（需要两个切口），而设计未规定第二个切口如何给出 ⇒ 这里明确拒绝，不擅自发明" .to_owned()));
    }
    if at == 0 || at + 1 >= nodes.len() {
        return Err(err_detail!(InvalidArgument, format!("at 必须是内部的节点下标（1..{}），两侧都要留节点", nodes.len().saturating_sub(2))));
    }
    let mut left = nodes[..=at].to_vec();
    let mut right = nodes[at..].to_vec();
    if let Some(map) = left[at].as_object_mut() {
        map.insert("out".to_owned(), json!([0.0, 0.0]));
    }
    if let Some(map) = right[0].as_object_mut() {
        map.insert("in".to_owned(), json!([0.0, 0.0]));
    }
    let mut left_data = data;
    left_data["nodes"] = json!(left);
    left_data["closed"] = json!(false);
    let mut right_data = left_data.clone();
    right_data["nodes"] = json!(right);
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let committed_left = ctx.commit(
        AtomKind::Supersede,
        json!({"object_id": object_id, "data": left_data}),
    );
    let committed_right = committed_left.as_ref().ok().map(|_| {
        ctx.commit(
            AtomKind::CreateObject,
            json!({"object_id": right_id, "layer_id": layer_id,
                   "type": "path", "data": right_data}),
        )
    });
    ctx.changeset = previous;
    let committed_left = committed_left?;
    let committed_right = committed_right.expect("左半成功后才建右半")?;
    Ok(json!({
        "ok": true,
        "op": "split",
        "object_id": object_id,
        "right_id": right_id,
        "at": at,
        "left_nodes": at + 1,
        "right_nodes": nodes.len() - at,
        "changeset_id": changeset,
        "head": committed_left.head_seq.max(committed_right.head_seq),
    }))
}

/// 闭合环的 RDP 简化（`combine_shapes` 用）：把环摊成「点列 + 首点」的开链
type PrimParts = (
    yanshi_render::object::ShapeKind,
    yanshi_core::Bbox,
    Vec<(f64, f64)>,
    Vec<yanshi_render::path::Subpath>,
    yanshi_render::path::FillRule,
);

fn simplify_closed_ring(ring: &[(f64, f64)], eps: f64) -> Vec<(f64, f64)> {
    if eps <= 0.0 || ring.len() < 4 {
        return ring.to_vec();
    }
    let mut open: Vec<(f64, f64)> = ring.to_vec();
    open.push(ring[0]);
    let mut out = yanshi_render::svg::rdp(&open, eps);
    if out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    let mut unique = out.clone();
    unique.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
    });
    unique.dedup();
    if unique.len() < 3 {
        return ring.to_vec();
    }
    out
}

/// **简易布尔 `combine_shapes`**（曲线/路径二期 §9）：位图路线，补
fn write_combine_shapes(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let invalid = |message: String| {
        err_detail!(InvalidArgument, message)
    };
    let Some(ids) = args.get("object_ids").and_then(Value::as_array) else {
        return Err(invalid(
            "object_ids 必填（形状对象 id 数组，至少 2 个）".to_owned(),
        ));
    };
    if ids.len() < 2 {
        return Err(invalid(format!(
            "object_ids 至少给 2 个形状，得到 {}",
            ids.len()
        )));
    }
    let mut object_ids: Vec<String> = Vec::with_capacity(ids.len());
    for value in ids {
        let Some(id) = value.as_str() else {
            return Err(invalid("object_ids 的元素必须是字符串".to_owned()));
        };
        object_ids.push(id.to_owned());
    }
    let mode = args.get("mode").and_then(Value::as_str).unwrap_or("union");
    if !matches!(mode, "union" | "subtract" | "intersect") {
        return Err(invalid(format!(
            "未知的 mode {mode}（可用：union / subtract / intersect）"
        )));
    }
    let engine = args
        .get("engine")
        .and_then(Value::as_str)
        .unwrap_or("bitmap");
    if !matches!(engine, "bitmap" | "vector") {
        return Err(invalid(format!(
            "未知的 engine {engine}（可用：bitmap（缺省）/ vector）"
        )));
    }
    let tolerance = args
        .get("tolerance")
        .and_then(Value::as_f64)
        .unwrap_or(0.15);
    if engine == "vector" {
        if !tolerance.is_finite() || tolerance <= 0.0 || tolerance > 5.0 {
            return Err(invalid(format!(
                "tolerance 必须是 (0, 5] 的数（矢量展平容差，像素），得到 {tolerance}"
            )));
        }
        if args.get("simplify").is_some() {
            return Err(invalid(
                "engine=vector 时 simplify 不适用（矢量路径不做 RDP 简化，轮廓精度由 tolerance 决定）"
                    .to_owned(),
            ));
        }
    } else if args.get("tolerance").is_some() {
        return Err(invalid(
            "tolerance 只在 engine=vector 时生效——请同时传 engine:\"vector\"".to_owned(),
        ));
    }
    let simplify = args.get("simplify").and_then(Value::as_f64).unwrap_or(0.5);
    if !simplify.is_finite() || simplify < 0.0 {
        return Err(invalid(format!(
            "simplify 必须是 ≥ 0 的数，得到 {simplify}"
        )));
    }
    let mut prims: Vec<PrimParts> = Vec::new();
    let mut extent: Option<(f64, f64, f64, f64)> = None;
    let mut first_layer: Option<String> = None;
    let mut first_data: Option<Value> = None;
    {
        let state = document_state(ctx)?;
        for id in &object_ids {
            let Some(object) = state.objects.get(id) else {
                return Err(err_detail!(ReferenceNotFound, format!("对象 {id} 不存在")));
            };
            if object.deleted_by.is_some() {
                return Err(invalid(format!("对象 {id} 已被删除")));
            }
            if first_layer.is_none() {
                first_layer = Some(object.layer_id.clone());
                first_data = Some(object.data.clone());
            }
            match yanshi_render::object::parse_object(object) {
                yanshi_render::object::Primitive::Shape {
                    kind,
                    bbox,
                    points,
                    subpaths,
                    fill_rule,
                    has_fill,
                    ..
                } => {
                    if !has_fill {
                        return Err(invalid(format!(
                            "对象 {id} 没有填充区域（纯描边形状布尔无从谈起；path 要先给填充色）"
                        )));
                    }
                    let shape_extent = match kind {
                        yanshi_render::object::ShapeKind::Path => {
                            yanshi_render::object::path_control_bbox(&subpaths)
                                .map(|(x, y, w, h)| (x, y, x + w, y + h))
                        }
                        _ => {
                            let mut e = (bbox.x, bbox.y, bbox.x + bbox.w, bbox.y + bbox.h);
                            for (x, y) in &points {
                                e.0 = e.0.min(*x);
                                e.1 = e.1.min(*y);
                                e.2 = e.2.max(*x);
                                e.3 = e.3.max(*y);
                            }
                            Some(e)
                        }
                    };
                    let Some(shape_extent) = shape_extent else {
                        return Err(invalid(format!("对象 {id} 的填充外延为空")));
                    };
                    extent = Some(match extent {
                        None => shape_extent,
                        Some((a, b, c, d)) => (
                            a.min(shape_extent.0),
                            b.min(shape_extent.1),
                            c.max(shape_extent.2),
                            d.max(shape_extent.3),
                        ),
                    });
                    prims.push((kind, bbox, points, subpaths, fill_rule));
                }
                _ => {
                    return Err(invalid(format!(
                        "对象 {id} 不是形状（combine_shapes 只吃 draw_shape 的形状对象；解析多边形布尔见 path_boolean）"
                    )));
                }
            }
        }
    }
    if engine == "vector" {
        return write_combine_shapes_vector(
            ctx,
            args,
            &prims,
            mode,
            tolerance,
            &object_ids,
            first_layer,
            first_data,
        );
    }
    let (ex0, ey0, ex1, ey1) = extent.expect("至少两个输入已累出外延");
    let x0 = ex0.floor() as i64;
    let y0 = ey0.floor() as i64;
    let x1 = ex1.ceil() as i64;
    let y1 = ey1.ceil() as i64;
    let width = (x1 - x0).max(0) as usize;
    let height = (y1 - y0).max(0) as usize;
    if width * height > 16_777_216 {
        return Err(invalid(format!(
            "形状外延 {width}×{height} 超过位图布尔的场上限（2^24 像素）——请改用 path_boolean（解析法）或先缩小形状"
        )));
    }
    let field_bbox =
        yanshi_core::Bbox::new(x0 as f64, y0 as f64, (x1 - x0) as f64, (y1 - y0) as f64);
    let mut field = vec![0.0f32; width * height];
    let mut started = false;
    for (kind, bbox, points, subpaths, fill_rule) in &prims {
        let coverage = match kind {
            yanshi_render::object::ShapeKind::Path => {
                yanshi_render::geometry::path_coverage_clipped(subpaths, 4, &field_bbox, *fill_rule)
            }
            _ => yanshi_render::render::shape_coverage_in(*kind, *bbox, points, &field_bbox),
        };
        if coverage.width == 0 || coverage.height == 0 {
            if started && mode == "intersect" {
                field.iter_mut().for_each(|v| *v = 0.0);
            }
            started = true;
            continue;
        }
        if started && mode == "intersect" {
            for fy in 0..height {
                for fx in 0..width {
                    let value = coverage.at_doc((x0 + fx as i64) as f64, (y0 + fy as i64) as f64);
                    let at = fy * width + fx;
                    field[at] *= value;
                }
            }
            started = true;
            continue;
        }
        let off_x = (coverage.bbox.x as i64 - x0) as usize;
        let off_y = (coverage.bbox.y as i64 - y0) as usize;
        for cy in 0..coverage.height as usize {
            for cx in 0..coverage.width as usize {
                let value = coverage.data[cy * coverage.width as usize + cx];
                let at = (off_y + cy) * width + (off_x + cx);
                field[at] = if !started {
                    value
                } else {
                    match mode {
                        "union" => field[at].max(value),
                        "subtract" => (field[at] - value).max(0.0),
                        _ => unreachable!("intersect 已在上面全场处理"),
                    }
                };
            }
        }
        started = true;
    }
    let loops = yanshi_render::svg::marching_squares(&field, width, height, (x0, y0), 0.5);
    let mut kept: Vec<Vec<(f64, f64)>> = Vec::new();
    for ring in loops {
        if ring.len() < 3 {
            continue;
        }
        let simplified = simplify_closed_ring(&ring, simplify);
        if simplified.len() < 3 {
            continue;
        }
        if yanshi_render::svg::signed_area(&simplified).abs() < 1.0 {
            continue;
        }
        kept.push(simplified);
    }
    if kept.is_empty() {
        return Err(err_detail!(PreconditionFailed, format!("布尔结果为空集（{} 的 {mode}）—— 空集没有可以落成对象的轮廓", object_ids.join(", "))));
    }
    let points_total: usize = kept.iter().map(Vec::len).sum();
    let result_id = args
        .get("result_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("combine_{}", yanshi_core::Ulid::new().encode()));
    let layer_id = args
        .get("layer_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or(first_layer)
        .unwrap_or_else(|| "layer_default".to_owned());
    let (min_x, min_y, max_x, max_y) = kept.iter().flat_map(|ring| ring.iter()).fold(
        (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ),
        |(a, b, c, d), (x, y)| (a.min(*x), b.min(*y), c.max(*x), d.max(*y)),
    );
    let result_bbox = json!({"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y});
    let (kind_name, geometry) = if kept.len() == 1 {
        let ring = &kept[0];
        (
            "polygon",
            json!({
                "kind": "polygon",
                "points": ring.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>(),
                "bbox": result_bbox.clone(),
            }),
        )
    } else {
        let subpaths_json: Vec<Value> = kept
            .iter()
            .map(|ring| {
                json!({
                    "start": [ring[0].0, ring[0].1],
                    "closed": true,
                    "segments": ring[1..].iter().map(|(x, y)| json!({"op": "L", "to": [x, y]})).collect::<Vec<_>>(),
                })
            })
            .collect();
        let geometry = json!({
            "kind": "path",
            "fill_rule": "evenodd",
            "subpaths": subpaths_json,
            "bbox": result_bbox.clone(),
        });
        yanshi_render::object::parse_path_subpaths(&geometry)
            .map_err(|reason| invalid(format!("内部错误：合成的 path 几何未通过校验：{reason}")))?;
        ("path", geometry)
    };
    let mut data = first_data.unwrap_or_else(|| json!({}));
    if !data.is_object() {
        data = json!({});
    }
    if let Some(map) = data.as_object_mut() {
        map.remove("nodes");
        map.remove("points");
        map.remove("closed");
    }
    if let Some(color) = args.get("color") {
        data["color"] = color.clone();
    }
    data["geometry"] = geometry;
    data["bbox"] = result_bbox;
    ctx.commit(
        AtomKind::CreateObject,
        json!({"object_id": result_id, "layer_id": layer_id, "type": "shape", "data": data}),
    )?;
    Ok(json!({
        "ok": true,
        "object_id": result_id,
        "mode": mode,
        "kind": kind_name,
        "loops": kept.len(),
        "points_total": points_total,
        "inputs_kept": true,
    }))
}

/// **矢量布尔 `combine_shapes`（engine=vector）**：输入形状先按
#[allow(clippy::too_many_arguments)]
fn write_combine_shapes_vector(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    prims: &[PrimParts],
    mode: &str,
    tolerance: f64,
    object_ids: &[String],
    first_layer: Option<String>,
    first_data: Option<Value>,
) -> Result<Value> {
    use yanshi_render::path::{flatten_subpath, FillRule, PathSeg, Subpath};
    use yanshi_render::polygon::BooleanMode;
    let invalid = |message: String| {
        err_detail!(InvalidArgument, message)
    };
    let bool_mode = match mode {
        "union" => BooleanMode::Union,
        "subtract" => BooleanMode::Subtract,
        _ => BooleanMode::Intersect,
    };
    let rings_of = |prim: &PrimParts| -> (Vec<Vec<(f64, f64)>>, FillRule) {
        let (kind, bbox, points, subpaths, fill_rule) = prim;
        match kind {
            yanshi_render::object::ShapeKind::Rect => (
                vec![vec![
                    (bbox.x, bbox.y),
                    (bbox.x + bbox.w, bbox.y),
                    (bbox.x + bbox.w, bbox.y + bbox.h),
                    (bbox.x, bbox.y + bbox.h),
                ]],
                *fill_rule,
            ),
            yanshi_render::object::ShapeKind::Ellipse => {
                const KAPPA: f64 = 0.552_284_749_830_79;
                let (cx, cy) = (bbox.x + bbox.w / 2.0, bbox.y + bbox.h / 2.0);
                let (rx, ry) = (bbox.w / 2.0, bbox.h / 2.0);
                let (dx, dy) = (rx * KAPPA, ry * KAPPA);
                let sub = Subpath {
                    start: (cx + rx, cy),
                    closed: true,
                    segments: vec![
                        PathSeg::Cubic {
                            c1: (cx + rx, cy + dy),
                            c2: (cx + dx, cy + ry),
                            to: (cx, cy + ry),
                        },
                        PathSeg::Cubic {
                            c1: (cx - dx, cy + ry),
                            c2: (cx - rx, cy + dy),
                            to: (cx - rx, cy),
                        },
                        PathSeg::Cubic {
                            c1: (cx - rx, cy - dy),
                            c2: (cx - dx, cy - ry),
                            to: (cx, cy - ry),
                        },
                        PathSeg::Cubic {
                            c1: (cx + dx, cy - ry),
                            c2: (cx + rx, cy - dy),
                            to: (cx + rx, cy),
                        },
                    ],
                };
                (vec![flatten_subpath(&sub, tolerance)], *fill_rule)
            }
            yanshi_render::object::ShapeKind::Polygon => (vec![points.clone()], *fill_rule),
            yanshi_render::object::ShapeKind::Path => (
                subpaths
                    .iter()
                    .map(|sub| flatten_subpath(sub, tolerance))
                    .collect(),
                *fill_rule,
            ),
        }
    };
    type RingSet = (Vec<Vec<(f64, f64)>>, FillRule);
    let mut acc: Option<RingSet> = None;
    let mut acc_empty = false;
    for prim in prims {
        let (rings, rule) = rings_of(prim);
        if acc_empty {
            if bool_mode == BooleanMode::Union {
                acc = Some((rings, rule));
                acc_empty = false;
            }
            continue;
        }
        let Some((acc_rings, acc_rule)) = acc.take() else {
            acc = Some((rings, rule));
            continue;
        };
        let out =
            yanshi_render::vecbool::boolean_rings(&acc_rings, acc_rule, &rings, rule, bool_mode)
                .map_err(|error| invalid(format!("矢量布尔无法进行：{}", error.detail())))?;
        if out.is_empty() {
            acc = Some((Vec::new(), FillRule::EvenOdd));
            acc_empty = true;
        } else {
            acc = Some((out, FillRule::EvenOdd));
        }
    }
    let kept: Vec<Vec<(f64, f64)>> = match acc {
        Some((rings, _)) if !acc_empty => rings,
        _ => {
            return Err(err_detail!(PreconditionFailed, format!("布尔结果为空集（{} 的 {mode}）—— 空集没有可以落成对象的轮廓", object_ids.join(", "))));
        }
    };
    let points_total: usize = kept.iter().map(Vec::len).sum();
    let result_id = args
        .get("result_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("combine_{}", yanshi_core::Ulid::new().encode()));
    let layer_id = args
        .get("layer_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or(first_layer)
        .unwrap_or_else(|| "layer_default".to_owned());
    let (min_x, min_y, max_x, max_y) = kept.iter().flat_map(|ring| ring.iter()).fold(
        (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ),
        |(a, b, c, d), (x, y)| (a.min(*x), b.min(*y), c.max(*x), d.max(*y)),
    );
    let result_bbox = json!({"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y});
    let subpaths_json: Vec<Value> = kept
        .iter()
        .map(|ring| {
            json!({
                "start": [ring[0].0, ring[0].1],
                "closed": true,
                "segments": ring[1..].iter().map(|(x, y)| json!({"op": "L", "to": [x, y]})).collect::<Vec<_>>(),
            })
        })
        .collect();
    let geometry = json!({
        "kind": "path",
        "fill_rule": "evenodd",
        "subpaths": subpaths_json,
        "bbox": result_bbox.clone(),
    });
    yanshi_render::object::parse_path_subpaths(&geometry)
        .map_err(|reason| invalid(format!("内部错误：合成的 path 几何未通过校验：{reason}")))?;
    let mut data = first_data.unwrap_or_else(|| json!({}));
    if !data.is_object() {
        data = json!({});
    }
    if let Some(map) = data.as_object_mut() {
        map.remove("nodes");
        map.remove("points");
        map.remove("closed");
    }
    if let Some(color) = args.get("color") {
        data["color"] = color.clone();
    }
    data["geometry"] = geometry;
    data["bbox"] = result_bbox;
    ctx.commit(
        AtomKind::CreateObject,
        json!({"object_id": result_id, "layer_id": layer_id, "type": "shape", "data": data}),
    )?;
    Ok(json!({
        "ok": true,
        "object_id": result_id,
        "mode": mode,
        "engine": "vector",
        "tolerance": tolerance,
        "kind": "path",
        "loops": kept.len(),
        "points_total": points_total,
        "inputs_kept": true,
    }))
}

/// **多边形布尔** ✓（设计 792 的 `boolean` ✓）。
fn write_path_boolean(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    use yanshi_render::polygon::{boolean, BooleanMode};
    let object_id = require_str(args, "object_id")?;
    let other_id = require_str(args, "other_id")?;
    let mode_name = require_str(args, "mode")?;
    let Some(mode) = BooleanMode::parse(&mode_name) else {
        return Err(err_detail!(InvalidArgument, format!("未知的布尔模式 {mode_name}（可用：union / intersect / subtract / xor）")));
    };
    let result_prefix = args
        .get("result_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("bool_{}", yanshi_core::Ulid::new().encode()));
    let (layer_id, first, second) = {
        let state = document_state(ctx)?;
        let read = |id: &str| -> Result<Vec<(f64, f64)>> {
            let Some(object) = state.objects.get(id) else {
                return Err(err_detail!(ReferenceNotFound, format!("对象 {id} 不存在")));
            };
            match object.object_type {
                yanshi_core::ObjectType::Path => {
                    let nodes = object
                        .data
                        .get("nodes")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let closed = object
                        .data
                        .get("closed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    Ok(yanshi_render::object::flatten_path(&nodes, closed))
                }
                yanshi_core::ObjectType::Stroke => Ok(object
                    .data
                    .get("points")
                    .and_then(Value::as_array)
                    .map(|points| points.iter().map(point_xy).collect())
                    .unwrap_or_default()),
                yanshi_core::ObjectType::Shape => {
                    let kind = object
                        .data
                        .get("geometry")
                        .and_then(|geometry| geometry.get("kind"))
                        .and_then(Value::as_str)
                        .unwrap_or("rect");
                    if kind != "polygon" {
                        return Err(err_detail!(InvalidArgument, format!("{id} 是 {kind} 形状 —— 布尔只支持多边形（请先 convert_to_shape）")));
                    }
                    Ok(object
                        .data
                        .get("geometry")
                        .and_then(|geometry| geometry.get("points"))
                        .and_then(Value::as_array)
                        .map(|points| points.iter().map(point_xy).collect())
                        .unwrap_or_default())
                }
                other => Err(err_detail!(InvalidArgument, format!("{id} 是 {other:?} —— 布尔只作用于路径、笔迹或多边形形状"))),
            }
        };
        let first = read(&object_id)?;
        let second = read(&other_id)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            unreachable!("上面已确认存在")
        };
        (object.layer_id.clone(), first, second)
    };
    let rings = boolean(&first, &second, mode).map_err(|error| {
        err_detail!(InvalidArgument, format!("布尔运算无法进行：{}", error.detail()))
    })?;
    if rings.is_empty() {
        return Err(err_detail!(PreconditionFailed, format!("布尔结果为空集（{} 与 {} 的 {}）—— 空集没有可以落成对象的多边形", object_id, other_id, mode.as_str())));
    }
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let style = {
        let state = document_state(ctx)?;
        state
            .objects
            .get(object_id.as_str())
            .map(|object| object.data.clone())
            .unwrap_or(Value::Null)
    };
    let mut created_ids: Vec<String> = Vec::new();
    let mut head = 0u64;
    let mut failure: Option<YanshiError> = None;
    for (index, ring) in rings.iter().enumerate() {
        let id = if index == 0 {
            result_prefix.clone()
        } else {
            format!("{result_prefix}_{}", index + 1)
        };
        let (min_x, min_y, max_x, max_y) = ring.iter().fold(
            (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ),
            |(min_x, min_y, max_x, max_y), (x, y)| {
                (min_x.min(*x), min_y.min(*y), max_x.max(*x), max_y.max(*y))
            },
        );
        let mut data = style.clone();
        if let Some(map) = data.as_object_mut() {
            map.remove("nodes");
            map.remove("points");
            map.remove("closed");
        }
        data["geometry"] = json!({
            "kind": "polygon",
            "points": ring.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>(),
            "bbox": {"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y},
        });
        data["bbox"] = json!({"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y});
        match ctx.commit(
            AtomKind::CreateObject,
            json!({"object_id": id, "layer_id": layer_id, "type": "shape", "data": data}),
        ) {
            Ok(result) => {
                head = head.max(result.head_seq);
                created_ids.push(id);
            }
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    if failure.is_none() {
        for source in [object_id.clone(), other_id.clone()] {
            match ctx.commit(AtomKind::Tombstone, json!({ "object_id": source })) {
                Ok(result) => head = head.max(result.head_seq),
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
    }
    ctx.changeset = previous;
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(json!({
        "ok": true,
        "op": "boolean",
        "mode": mode.as_str(),
        "object_id": object_id,
        "other_id": other_id,
        "results": created_ids,
        "rings": rings.len(),
        "area": rings.iter().map(|ring| yanshi_render::polygon::area(ring)).sum::<f64>(),
        "changeset_id": changeset,
        "head": head,
    }))
}

/// **把路径（或笔迹）转换成多边形形状** ✓（设计 792 的 `convert_to_shape` ✓）。
fn write_convert_to_shape(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let shape_id = args
        .get("shape_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("shape_{}", yanshi_core::Ulid::new().encode()));
    let (layer_id, data, object_type) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
        };
        (
            object.layer_id.clone(),
            object.data.clone(),
            object.object_type,
        )
    };
    let points: Vec<(f64, f64)> = match object_type {
        yanshi_core::ObjectType::Path => {
            let nodes = data
                .get("nodes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let closed = data.get("closed").and_then(Value::as_bool).unwrap_or(false);
            yanshi_render::object::flatten_path(&nodes, closed)
        }
        yanshi_core::ObjectType::Stroke => data
            .get("points")
            .and_then(Value::as_array)
            .map(|points| points.iter().map(point_xy).collect())
            .unwrap_or_default(),
        other => {
            return Err(err_detail!(InvalidArgument, format!("{object_id} 是 {other:?}（convert_to_shape 只接受路径或笔迹；形状无需再转）")))
        }
    };
    if points.len() < 3 {
        return Err(err_detail!(InvalidArgument, format!("多边形至少需要三个顶点（当前 {} 个）—— 少于三个点转成形状没有面积可言", points.len())));
    }
    let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let mut shape_data = data;
    if let Some(map) = shape_data.as_object_mut() {
        map.remove("nodes");
        map.remove("points");
        map.remove("closed");
    }
    shape_data["geometry"] = json!({
        "kind": "polygon",
        "points": points.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>(),
        "bbox": {"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y},
    });
    shape_data["bbox"] = json!({"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y});
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let created = ctx.commit(
        AtomKind::CreateObject,
        json!({"object_id": shape_id, "layer_id": layer_id, "type": "shape", "data": shape_data}),
    );
    let removed = created
        .as_ref()
        .ok()
        .map(|_| ctx.commit(AtomKind::Tombstone, json!({ "object_id": object_id })));
    ctx.changeset = previous;
    let created = created?;
    let removed = removed.expect("建好形状后才 tombstone 原对象")?;
    Ok(json!({
        "ok": true,
        "shape_id": shape_id,
        "from": object_id,
        "vertices": points.len(),
        "bbox": [min_x, min_y, max_x - min_x, max_y - min_y],
        "changeset_id": changeset,
        "head": created.head_seq.max(removed.head_seq),
    }))
}

/// **把笔迹转换成路径** ✓（设计 792 的 `convert_to_path` ✓）。
fn write_convert_to_path(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let path_id = args
        .get("path_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("path_{}", yanshi_core::Ulid::new().encode()));
    let (layer_id, data) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
        };
        if object.object_type != yanshi_core::ObjectType::Stroke {
            return Err(err_detail!(InvalidArgument, format!("{object_id} 不是笔迹（本片的 convert_to_path 只从笔迹转换；路径转路径无需转换）")));
        }
        (object.layer_id.clone(), object.data.clone())
    };
    let Some(points) = data.get("points").and_then(Value::as_array).cloned() else {
        return Err(err_detail!(InvalidArgument, format!("{object_id} 没有 points")));
    };
    if points.len() < 2 {
        return Err(err_detail!(InvalidArgument, "路径至少需要两个节点".to_owned()));
    }
    let nodes: Vec<Value> = points
        .iter()
        .filter_map(|point| {
            let (x, y) = if let Some(pair) = point.as_array() {
                (pair.first()?.as_f64()?, pair.get(1)?.as_f64()?)
            } else {
                (point.get("x")?.as_f64()?, point.get("y")?.as_f64()?)
            };
            Some(json!({"x": x, "y": y, "in": [0.0, 0.0], "out": [0.0, 0.0]}))
        })
        .collect();
    let mut path_data = data;
    if let Some(map) = path_data.as_object_mut() {
        map.remove("points");
    }
    path_data["nodes"] = json!(nodes);
    path_data["closed"] = json!(false);
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let created = ctx.commit(
        AtomKind::CreateObject,
        json!({"object_id": path_id, "layer_id": layer_id, "type": "path", "data": path_data}),
    );
    let removed = created
        .as_ref()
        .ok()
        .map(|_| ctx.commit(AtomKind::Tombstone, json!({ "object_id": object_id })));
    ctx.changeset = previous;
    let created = created?;
    let removed = removed.expect("建好路径后才 tombstone 原笔迹")?;
    Ok(json!({
        "ok": true,
        "path_id": path_id,
        "from": object_id,
        "nodes": nodes.len(),
        "changeset_id": changeset,
        "head": created.head_seq.max(removed.head_seq),
    }))
}

/// **旋转 / 缩放 / 平移一个对象** ✓（设计 783 的 `transform_object` ✓）。
fn write_transform_object(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let compose = optional_bool(args, "compose").unwrap_or(true);
    let (current, bbox) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
        };
        (
            object.transform,
            yanshi_render::object::object_bbox_in(&state, object),
        )
    };
    let anchor = match args.get("anchor") {
        Some(anchor) if !anchor.is_null() => {
            let x = anchor.get("x").and_then(Value::as_f64);
            let y = anchor.get("y").and_then(Value::as_f64);
            match (x, y) {
                (Some(x), Some(y)) => (x, y),
                _ => {
                    return Err(err_detail!(InvalidArgument, "anchor 需要 {x, y}".to_owned()))
                }
            }
        }
        _ => match bbox {
            Some(bbox) => (bbox.x + bbox.w / 2.0, bbox.y + bbox.h / 2.0),
            None => {
                return Err(err_detail!(PreconditionFailed, "对象当前没有可用的包围盒，无法推出缺省 anchor；请显式给出 anchor" .to_owned()))
            }
        },
    };
    let requested = ["rotate", "scale", "translate"]
        .iter()
        .filter(|key| {
            args.get(**key)
                .map(|value| !value.is_null())
                .unwrap_or(false)
        })
        .count();
    let mut local = [1.0f64, 0.0, 0.0, 1.0, 0.0, 0.0];
    if let Some(rotate) = args.get("rotate").filter(|value| !value.is_null()) {
        let degrees = rotate
            .get("degrees")
            .and_then(Value::as_f64)
            .ok_or_else(|| {
                err_detail!(InvalidArgument, "rotate 需要 {degrees}".to_owned())
            })?;
        let radians = degrees.to_radians();
        let (sin, cos) = (radians.sin(), radians.cos());
        local = [cos, sin, -sin, cos, 0.0, 0.0];
    } else if let Some(scale) = args.get("scale").filter(|value| !value.is_null()) {
        let sx = scale.get("x").and_then(Value::as_f64).unwrap_or(1.0);
        let sy = scale.get("y").and_then(Value::as_f64).unwrap_or(sx);
        if sx.abs() < 1e-6 && sy.abs() < 1e-6 {
            return Err(err_detail!(InvalidArgument, "scale 不能两个方向都为 0（会把对象压成空）".to_owned()));
        }
        local = [sx, 0.0, 0.0, sy, 0.0, 0.0];
    } else if let Some(translate) = args.get("translate").filter(|value| !value.is_null()) {
        local = [
            1.0,
            0.0,
            0.0,
            1.0,
            translate.get("dx").and_then(Value::as_f64).unwrap_or(0.0),
            translate.get("dy").and_then(Value::as_f64).unwrap_or(0.0),
        ];
    }
    if requested != 1 {
        return Err(err_detail!(InvalidArgument, "请给出 rotate / scale / translate **其中之一**（同时给多个会让叠加顺序变成没说清的事）" .to_owned()));
    }
    let about_anchor = yanshi_core::Transform {
        matrix: [
            local[0],
            local[1],
            local[2],
            local[3],
            local[4] + anchor.0 - (local[0] * anchor.0 + local[2] * anchor.1),
            local[5] + anchor.1 - (local[1] * anchor.0 + local[3] * anchor.1),
        ],
        pivot: [0.0, 0.0],
    };
    let final_transform = if compose {
        compose_transforms(&about_anchor, &current)
    } else {
        about_anchor
    };
    let allow_non_uniform_scale = optional_bool(args, "allow_non_uniform_scale").unwrap_or(false);
    {
        let state = document_state(ctx)?;
        if let Some(object) = state.objects.get(object_id.as_str()) {
            if object.data.get("baked_base").and_then(Value::as_bool) == Some(true) {
                yanshi_core::bake::validate_affine(
                    yanshi_core::bake::Affine2D(final_transform.matrix),
                    allow_non_uniform_scale,
                )?;
            }
            if object.object_type == yanshi_core::ObjectType::Liquify {
                return Err(err_detail!(PreconditionFailed, "液化对象未压平：transform_primitive 不变换液化网格，请先 bake_layer 固化液化后再变换"));
            }
        }
    }
    let result = ctx.commit(
        AtomKind::Move,
        json!({"object_id": object_id,
               "transform": {"matrix": final_transform.matrix, "pivot": final_transform.pivot},
               "allow_non_uniform_scale": allow_non_uniform_scale}),
    )?;
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "anchor": [anchor.0, anchor.1],
        "composed": compose,
        "matrix": final_transform.matrix,
        "head": result.head_seq,
    }))
}

/// 对象 id 在文档里的**槽位三态**（期 1 E-b）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObjectSlot {
    /// 存活：走正常更新路。
    Alive,
    /// 从未存在：走正常新建路。
    Absent,
    /// **墓碑**：对象表里留着已删除条目——fold 的 CreateObject 用
    Tombstoned,
}

/// 槽位判定（纯函数、只读状态）。对象 id 是**文档全局**的
fn object_slot(state: &DocumentState, object_id: &str) -> ObjectSlot {
    match state.objects.get(object_id) {
        None => ObjectSlot::Absent,
        Some(object) if object.is_deleted() => ObjectSlot::Tombstoned,
        Some(_) => ObjectSlot::Alive,
    }
}

/// `object_slot` 的 ctx 入口（写入路径的前置检查，期 1 E-b 设计名）。
fn ensure_object_slot(ctx: &mut ToolContext<'_>, object_id: &str) -> Result<ObjectSlot> {
    let state = document_state(ctx)?;
    Ok(object_slot(&state, object_id))
}

/// 删掉某对象的全部 `Tombstone` 原子 id（日志序）——`restore_object`
fn tombstone_atom_ids(document: &crate::document::Document, object_id: &str) -> Vec<String> {
    let mut tombstones = Vec::new();
    for atom in document.log().iter() {
        if atom.kind != AtomKind::Tombstone {
            continue;
        }
        if atom.payload.get("object_id").and_then(Value::as_str) == Some(object_id) {
            tombstones.push(atom.id.clone());
        }
    }
    tombstones
}

/// **复活墓碑对象**（期 1 E-b 的 revive 半程）：逐条 `Revert` 其
fn revive_object(ctx: &mut ToolContext<'_>, object_id: &str) -> Result<Vec<String>> {
    let tombstones = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        tombstone_atom_ids(document, object_id)
    };
    let mut reverted = Vec::new();
    for tombstone in &tombstones {
        ctx.commit(AtomKind::Revert, json!({ "target": tombstone }))?;
        reverted.push(tombstone.clone());
    }
    Ok(reverted)
}

/// **恢复已删除的对象** ✓（设计 783 的 `restore_object` ✓）。
fn write_restore_object(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let (tombstones, state_present, alive) = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        let tombstones = tombstone_atom_ids(document, object_id.as_str());
        let state = document.state();
        let present = state.objects.contains_key(object_id.as_str());
        let alive = state
            .objects
            .get(object_id.as_str())
            .map(|object| !object.is_deleted())
            .unwrap_or(false);
        (tombstones, present, alive)
    };
    if !state_present {
        return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 从未存在过（日志里没有它的删除记录，也不在状态里）")));
    }
    if tombstones.is_empty() {
        return Err(err_detail!(PreconditionFailed, format!("对象 {object_id} 没有被删除过，无需恢复")));
    }
    if alive {
        return Ok(
            json!({"ok": true, "object_id": object_id, "restored": false,
                         "note": "对象当前是活的（删除已被撤销过），无需恢复"}),
        );
    }
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let mut reverted: Vec<String> = Vec::new();
    let mut failure: Option<YanshiError> = None;
    for tombstone in &tombstones {
        match ctx.commit(AtomKind::Revert, json!({ "target": tombstone })) {
            Ok(_) => reverted.push(tombstone.clone()),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    ctx.changeset = previous;
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "restored": true,
        "reverted_tombstones": reverted,
        "changeset_id": changeset,
    }))
}

/// 原子涉及的 `object_id` / `layer_id` ✓（工具与历史检索都按这两个字段过滤 ✓）。
fn atom_object_id(atom: &yanshi_core::Atom) -> Option<&str> {
    atom.payload.get("object_id").and_then(Value::as_str)
}

fn atom_layer_id(atom: &yanshi_core::Atom) -> Option<&str> {
    atom.payload.get("layer_id").and_then(Value::as_str)
}

/// 一份"原子的摘要" ✓（历史类只读工具共用一个形状 ✓ ⇒ 不会各自长出不同字段 ✓）。
fn atom_summary(atom: &yanshi_core::Atom) -> Value {
    json!({
        "atom_id": atom.id,
        "seq": atom.seq,
        "kind": atom.kind,
        "actor": atom.actor,
        "session": atom.session,
        "changeset_id": atom.changeset_id,
        "timestamp": atom.timestamp,
        "object_id": atom_object_id(atom),
        "layer_id": atom_layer_id(atom),
        "heavy": atom.is_heavy(),
        "state_effect": atom.kind.is_state_effect(),
    })
}

/// **一个对象的原子版本链** ✓（设计 776 的 `get_object_history` ✓）。
fn read_get_object_history(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let state = document.state().clone();
    let Some(object) = state.objects.get(object_id.as_str()) else {
        return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
    };
    let versions: Vec<String> = object.versions.clone();
    let mut action: std::collections::BTreeMap<String, (u64, String)> =
        std::collections::BTreeMap::new();
    for atom in document.log().iter() {
        if atom.kind != AtomKind::Revert && atom.kind != AtomKind::Reapply {
            continue;
        }
        if let Some(target) = atom.payload.get("target").and_then(Value::as_str) {
            action.insert(target.to_owned(), (atom.seq, atom.kind.as_str().to_owned()));
        }
    }
    let by_id: std::collections::BTreeMap<String, Value> = document
        .log()
        .iter()
        .map(|atom| (atom.id.clone(), atom_summary(atom)))
        .collect();
    let chain: Vec<Value> = versions
        .iter()
        .filter_map(|atom_id| by_id.get(atom_id).cloned())
        .map(|mut summary| {
            let reverted = summary
                .get("atom_id")
                .and_then(Value::as_str)
                .and_then(|atom_id| action.get(atom_id))
                .map(|(_, kind)| kind == "revert")
                .unwrap_or(false);
            summary["reverted"] = json!(reverted);
            summary
        })
        .collect();
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "type": format!("{:?}", object.object_type).to_lowercase(),
        "deleted": object.is_deleted(),
        "versions": chain,
        "count": chain.len(),
        "head_seq": document.head_seq(),
    }))
}

/// **按条件检索原子** ✓（设计 776 的 `find_atom` ✓）。
fn normalize_color(value: Option<&Value>) -> Value {
    let Some(value) = value else {
        return Value::Null;
    };
    match value {
        Value::Array(items) if items.len() >= 3 => {
            let channel = |index: usize, fallback: u64| {
                items.get(index).and_then(Value::as_u64).unwrap_or(fallback)
            };
            let alpha = items.get(3).and_then(Value::as_u64).unwrap_or(255);
            serde_json::json!({
                "r": channel(0, 0),
                "g": channel(1, 0),
                "b": channel(2, 0),
                "a": alpha,
            })
        }
        other => other.clone(),
    }
}

fn read_get_stroke_log(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let limit = optional_count(args, "limit")?.unwrap_or(50).min(500) as usize;
    let offset = optional_count(args, "offset")?.unwrap_or(0) as usize;
    let since = optional_count(args, "since_seq")?.unwrap_or(0);
    let layer_filter = optional_str(args, "layer_id");
    let object_filter = optional_str(args, "object_id");
    let group_filter = optional_str(args, "group_id");
    let newest_first = optional_str(args, "order").as_deref() == Some("newest");
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let mut all: Vec<Value> = Vec::new();
    let mut last_action: std::collections::BTreeMap<String, (u64, bool)> =
        std::collections::BTreeMap::new();
    for atom in document.log().iter() {
        if atom.kind != AtomKind::Revert && atom.kind != AtomKind::Reapply {
            continue;
        }
        if let Some(target) = atom.payload.get("target").and_then(Value::as_str) {
            last_action.insert(target.to_owned(), (atom.seq, atom.kind == AtomKind::Revert));
        }
    }
    let reverted: std::collections::HashSet<String> = last_action
        .iter()
        .filter(|(_, (_, is_revert))| *is_revert)
        .map(|(id, _)| id.clone())
        .collect();
    let mut reverted_excluded = 0usize;
    for atom in document.log().iter() {
        if atom.seq <= since {
            continue;
        }
        let owned_source;
        let source = match atom.payload.get("source").filter(|value| value.is_object()) {
            Some(source) => source,
            None => {
                if !matches!(atom.kind, AtomKind::DrawStroke | AtomKind::Erase) {
                    continue;
                }
                let Some(data) = atom.payload.get("data").filter(|value| value.is_object()) else {
                    continue;
                };
                owned_source = json!({
                    "kind": "draw",
                    "points": data.get("points").cloned().unwrap_or(Value::Null),
                    "color": normalize_color(data.get("color")),
                    "size": data.get("size").cloned().unwrap_or(Value::Null),
                });
                &owned_source
            }
        };
        let source_kind = source
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !matches!(source_kind, "brush" | "medium" | "draw") {
            continue;
        }
        if layer_filter
            .as_deref()
            .is_some_and(|want| atom_layer_id(atom) != Some(want))
        {
            continue;
        }
        if object_filter
            .as_deref()
            .is_some_and(|want| atom_object_id(atom) != Some(want))
        {
            continue;
        }
        if group_filter
            .as_deref()
            .is_some_and(|want| atom.group_id.as_deref() != Some(want))
        {
            continue;
        }
        if reverted.contains(&atom.id) {
            reverted_excluded += 1;
            continue;
        }
        let points = source
            .get("points")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        let point_list: Vec<&Value> = points
            .as_array()
            .map(|items| items.iter().collect())
            .unwrap_or_default();
        let coordinate = |item: Option<&&Value>| -> Value {
            let Some(item) = item else {
                return Value::Null;
            };
            let pair = item.as_array();
            match pair {
                Some(pair) => json!({
                    "x": pair.first().and_then(Value::as_f64),
                    "y": pair.get(1).and_then(Value::as_f64),
                }),
                None => Value::Null,
            }
        };
        let pressures: Vec<f64> = point_list
            .iter()
            .filter_map(|item| {
                item.as_array()
                    .and_then(|pair| pair.get(2))
                    .and_then(Value::as_f64)
            })
            .collect();
        let pressure = if pressures.is_empty() {
            Value::Null
        } else {
            let min = pressures.iter().copied().fold(f64::INFINITY, f64::min);
            let max = pressures.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            json!({
                "min": min,
                "max": max,
                "first": pressures.first(),
                "last": pressures.last(),
            })
        };
        let region = atom.payload.get("region").cloned().unwrap_or(Value::Null);
        all.push(json!({
            "seq": atom.seq,
            "atom_id": atom.id,
            "kind": source_kind,
            "layer_id": atom_layer_id(atom),
            "object_id": atom_object_id(atom),
            "message": atom.message,
            "brush": source.get("brush"),
            "medium": source.get("medium"),
            "size": source.get("size"),
            "color": normalize_color(source.get("color")),
            "color_to": source.get("color_to"),
            "hardness": source.get("hardness"),
            "opacity": source.get("opacity"),
            "smooth": source.get("smooth"),
            "seed": source.get("seed"),
            "points": points,
            "points_count": point_list.len(),
            "bbox": region,
            "first_point": coordinate(point_list.first()),
            "last_point": coordinate(point_list.last()),
            "pressure": pressure,
            "timestamp": atom.timestamp,
        }));
    }
    if newest_first {
        all.reverse();
    }
    let total = all.len();
    let page: Vec<Value> = all.into_iter().skip(offset).take(limit).collect();
    let returned = page.len();
    Ok(json!({
        "ok": true,
        "entries": page,
        "returned": returned,
        "total": total,
        "reverted_excluded": reverted_excluded,
        "offset": offset,
        "limit": limit,
        "next_offset": if offset + returned < total { json!(offset + returned) } else { Value::Null },
        "truncated": offset + returned < total,
        "note": "这是**原子日志**的视图 ✓ ⇒ 跟文档走（清 /tmp、换 session、重启都在 ✓）。                 `bbox` 是原子里的 `region` ✓；逐点 `time_ms` **没有**保存在原子里 ✗ ⇒ 只有原子时间戳 ✓。                 已撤销的原子不列，`total` 只数 live 笔；`reverted_excluded` 是被排除的已撤销笔数（`total + reverted_excluded` = 全部匹配数）✓。",
    }))
}

fn read_find_atom(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let since = optional_count(args, "since_seq")?.unwrap_or(0);
    let requested_limit = optional_count(args, "limit")?.unwrap_or(200);
    let limit = requested_limit.min(2000) as usize;
    let kind_filter = optional_str(args, "kind");
    let actor_filter = optional_str(args, "actor");
    let object_filter = optional_str(args, "object_id");
    let layer_filter = optional_str(args, "layer_id");
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let matched: Vec<&yanshi_core::Atom> = document
        .log()
        .iter()
        .filter(|atom| atom.seq > since)
        .filter(|atom| {
            kind_filter
                .as_deref()
                .is_none_or(|kind| atom.kind.as_str() == kind)
        })
        .filter(|atom| {
            actor_filter
                .as_deref()
                .is_none_or(|actor| atom.actor == actor)
        })
        .filter(|atom| {
            object_filter
                .as_deref()
                .is_none_or(|object_id| atom_object_id(atom) == Some(object_id))
        })
        .filter(|atom| {
            layer_filter
                .as_deref()
                .is_none_or(|layer_id| atom_layer_id(atom) == Some(layer_id))
        })
        .collect();
    let total = matched.len();
    let atoms: Vec<Value> = matched.into_iter().take(limit).map(atom_summary).collect();
    let next_since = atoms
        .last()
        .and_then(|atom| atom.get("seq"))
        .and_then(Value::as_u64);
    let has_more = total > limit && next_since.is_some();
    Ok(json!({
        "ok": true,
        "atoms": atoms,
        "returned": atoms.len(),
        "total_matched": total,
        "truncated": has_more,
        "limit": limit,
        "limit_requested": requested_limit,
        "limit_clamped": requested_limit as usize > limit,
        "next_since": next_since,
    }))
}

/// **两个序号之间的日志差分** ✓（设计 776 的 `get_diff` ✓）。
fn read_get_diff(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let from_seq = optional_count(args, "from_seq")?.unwrap_or(0);
    let limit = optional_count(args, "limit")?.unwrap_or(500).min(5000) as usize;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let head = document.head_seq();
    let to_seq = optional_count(args, "to_seq")?.unwrap_or(head);
    if to_seq < from_seq {
        return Err(err_detail!(InvalidArgument, format!("to_seq {to_seq} 小于 from_seq {from_seq}")));
    }
    let mut atoms: Vec<Value> = Vec::new();
    let mut by_kind: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    let mut objects: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut layers: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for atom in document.log().iter() {
        if atom.seq <= from_seq || atom.seq > to_seq {
            continue;
        }
        *by_kind.entry(atom.kind.as_str().to_owned()).or_insert(0) += 1;
        if let Some(object_id) = atom_object_id(atom) {
            objects.insert(object_id.to_owned());
        }
        if let Some(layer_id) = atom_layer_id(atom) {
            layers.insert(layer_id.to_owned());
        }
        if atoms.len() < limit {
            atoms.push(atom_summary(atom));
        }
    }
    Ok(json!({
        "ok": true,
        "from_seq": from_seq,
        "to_seq": to_seq,
        "head_seq": head,
        "atoms": atoms,
        "atom_count": atoms.len(),
        "by_kind": by_kind,
        "objects": objects.into_iter().collect::<Vec<_>>(),
        "layers": layers.into_iter().collect::<Vec<_>>(),
    }))
}

/// **引用图的向上方向** ✓（设计 776 的 `get_ancestors` ✓）。
fn read_get_ancestors(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let state = document_state(ctx)?;
    if !state.objects.contains_key(object_id.as_str()) {
        return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
    }
    let mut chain: Vec<Value> = Vec::new();
    let mut cursor = object_id.clone();
    let mut visited: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for _ in 0..64 {
        let master = state
            .objects
            .get(&cursor)
            .and_then(|object| object.data.get("master_ref"))
            .and_then(|master_ref| master_ref.get("object_id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let Some(master) = master else { break };
        if !visited.insert(master.clone()) {
            chain.push(json!({"object_id": master, "cycle": true}));
            break;
        }
        chain.push(json!({ "object_id": master }));
        cursor = master;
    }
    Ok(json!({"ok": true, "object_id": object_id, "ancestors": chain, "count": chain.len()}))
}

fn read_get_descendants(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let state = document_state(ctx)?;
    if !state.objects.contains_key(object_id.as_str()) {
        return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
    }
    let descendants = yanshi_render::dirty::dependents_of(&state, &object_id);
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "descendants": descendants,
        "count": descendants.len(),
    }))
}

fn read_get_changesets(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let limit = optional_count(args, "limit")?.unwrap_or(100).min(1000) as usize;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let mut order: Vec<String> = Vec::new();
    let mut grouped: std::collections::BTreeMap<String, Vec<(u64, String, String)>> =
        std::collections::BTreeMap::new();
    for atom in document.log().atoms() {
        let Some(changeset) = atom.changeset_id.clone() else {
            continue;
        };
        let entry = grouped.entry(changeset.clone()).or_default();
        if entry.is_empty() {
            order.push(changeset);
        }
        entry.push((atom.seq, atom.id.clone(), kind_label(&atom.kind)));
    }
    let changesets: Vec<Value> = order
        .iter()
        .rev()
        .take(limit)
        .map(|changeset| {
            let atoms = grouped.get(changeset).cloned().unwrap_or_default();
            json!({
                "changeset_id": changeset,
                "atoms": atoms.len(),
                "first_seq": atoms.first().map(|(seq, _, _)| *seq),
                "last_seq": atoms.last().map(|(seq, _, _)| *seq),
                "kinds": atoms.iter().map(|(_, _, kind)| kind.clone()).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({"ok": true, "changesets": changesets, "count": changesets.len()}))
}

/// **整体撤销一个变更集** ✓（设计 793 ✓）。
type Gesture = (Option<String>, Vec<(u64, String, String)>);

/// **撤销最后 N 笔** ✓（目标 ⑦ ✓）—— **一笔 = 同一个 `object_id` 的全部原子** ✓。
fn collect_gestures(
    document: &crate::document::Document,
    want_alive: bool,
) -> (Vec<Gesture>, usize) {
    let mut gestures: Vec<Gesture> = Vec::new();
    let mut ignored: usize = 0;
    let alive: std::collections::HashSet<String> = document
        .state()
        .alive_objects()
        .iter()
        .map(|object| object.id.clone())
        .collect();
    let all_atoms = document.log().atoms();
    let suppressed = yanshi_core::compute_suppressed(all_atoms);
    let mut atoms: Vec<&yanshi_core::Atom> = all_atoms.iter().collect();
    atoms.sort_by_key(|atom| atom.seq);
    for atom in atoms.iter().rev() {
        if atom.kind == yanshi_core::AtomKind::CreateDocument {
            continue;
        }
        let entry = (atom.seq, atom.id.to_string(), format!("{:?}", atom.kind));
        let Some(object) = atom.object_id().map(str::to_owned).or_else(|| {
            if atom.kind == AtomKind::UpdateMask {
                atom.payload
                    .get("mask_id")
                    .and_then(Value::as_str)
                    .map(|id| format!("mask:{id}"))
            } else {
                None
            }
        }) else {
            ignored += 1;
            continue;
        };
        let current = if object.starts_with("mask:") {
            !suppressed.contains(&atom.id)
        } else {
            alive.contains(&object)
        };
        let matches = if want_alive { current } else { !current };
        if !matches {
            ignored += 1;
            continue;
        }
        match gestures.last_mut() {
            Some((last_object, items)) if *last_object == Some(object.clone()) => {
                items.push(entry);
            }
            _ => gestures.push((Some(object), vec![entry])),
        }
    }
    (gestures, ignored)
}

/// **只读的撤销状态** ✓（F02）：报"现在还能撤几笔／重做几笔"，**什么也不改**。
fn read_get_undo_status(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let (gestures, ignored) = collect_gestures(document, true);
    Ok(json!({
        "remaining_gestures": gestures.len(),
        "ignored_atoms": ignored,
        "note": "只读查询：没有改动任何内容（与 undo_last 的 remaining_gestures 同源）",
    }))
}

fn write_undo_last(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let requested = args
        .get("count")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1) as usize;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let (gestures, ignored) = collect_gestures(document, true);
    if gestures.is_empty() {
        return Ok(json!({
            "undone": [],
            "undone_count": 0,
            "remaining_gestures": 0,
            "message": "**没有可撤销的笔迹** ✗ ⇒ 这个文档里除了创建本身，还没有内容原子 ✓",
            "note": "**结构改动不在这里撤** ✓（例如建层/删层/重排 ✓）⇒ 用 `revert` 或 `revert_changeset` ✓",
        }));
    }
    let take = requested.min(gestures.len());
    let mut undone: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    for (object, items) in gestures.iter().take(take) {
        for (seq, atom_id, kind) in items {
            if kind == "Revert" || kind == "Reapply" {
                skipped.push(json!({ "seq": seq, "atom_id": atom_id, "kind": kind, "reason": "历史原子本身不撤（折叠层与校验层对嵌套撤销有分歧 ⇒ 不擅自决定）" }));
                continue;
            }
            match write_history_atom(
                ctx,
                &json!({ "atom_id": atom_id }),
                yanshi_core::AtomKind::Revert,
                "atom_id",
            ) {
                Ok(_) => undone.push(
                    json!({ "seq": seq, "atom_id": atom_id, "kind": kind, "object_id": object }),
                ),
                Err(error) => skipped.push(json!({
                    "seq": seq, "atom_id": atom_id, "kind": kind,
                    "reason": format!("{error}"),
                })),
            }
        }
    }
    let undone_count = undone.len();
    Ok(json!({
        "undone": undone,
        "skipped": skipped,
        "undone_count": undone_count,
        "gestures_undone": take,
        "gestures_total": gestures.len(),
        "remaining_gestures": gestures.len().saturating_sub(take),
        "ignored_non_content_atoms": ignored,
        "hint": "要恢复就对这些 atom_id 用 `reapply`；`count` 可以一次撤多笔 ✓",
    }))
}

/// **重做最后 N 笔被撤销的笔迹** ✓（`undo_last` 的对称面 ✓）。
fn write_redo_last(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let requested = args
        .get("count")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1) as usize;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let (gestures, ignored) = collect_gestures(document, false);
    if gestures.is_empty() {
        return Ok(json!({
            "redone": [],
            "redone_count": 0,
            "remaining_gestures": 0,
            "message": "**没有可重做的笔迹** ✗ ⇒ 没有哪一笔处于「被撤销」状态 ✓",
        }));
    }
    let take = requested.min(gestures.len());
    let mut redone: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    for (object, items) in gestures.iter().take(take) {
        for (seq, atom_id, kind) in items {
            if kind == "Revert" || kind == "Reapply" {
                skipped.push(json!({ "seq": seq, "atom_id": atom_id, "kind": kind, "reason": "历史原子本身不重做" }));
                continue;
            }
            match write_history_atom(
                ctx,
                &json!({ "atom_id": atom_id }),
                yanshi_core::AtomKind::Reapply,
                "atom_id",
            ) {
                Ok(_) => redone.push(json!({ "seq": seq, "atom_id": atom_id, "kind": kind, "object_id": object })),
                Err(error) => skipped.push(json!({ "seq": seq, "atom_id": atom_id, "kind": kind, "reason": format!("{error}") })),
            }
        }
    }
    let redone_count = redone.len();
    Ok(json!({
        "redone": redone,
        "skipped": skipped,
        "redone_count": redone_count,
        "gestures_redone": take,
        "gestures_total": gestures.len(),
        "remaining_gestures": gestures.len().saturating_sub(take),
        "ignored_non_content_atoms": ignored,
        "hint": "再撤掉它们用 `undo_last` ✓",
    }))
}

/// **读工作区偏好** ✓（目标 ⑧-1 ✓）。
fn read_get_preferences(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let keys: Option<Vec<String>> = args.get("keys").and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect()
    });
    let preferences = ctx.workspace.preferences(keys.as_deref());
    let count = preferences.as_object().map(|map| map.len()).unwrap_or(0);
    Ok(json!({
        "preferences": preferences,
        "count": count,
        "persisted": ctx.workspace.is_file_backed(),
        "where": if ctx.workspace.is_file_backed() {
            "<工作区根>/preferences.json"
        } else {
            "（纯内存工作区 ⇒ 只在本次进程内有效 ✗）"
        },
    }))
}

/// **合并写入工作区偏好** ✓（目标 ⑧-1 ✓）。
fn write_set_reference(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let blob_hash = require_str(args, "blob_hash")?;
    let parsed: yanshi_core::BlobHash = blob_hash.parse().map_err(|_| {
        err_detail!(InvalidArgument, format!("blob_hash 必须是 `sha256:<64 位十六进制>`（收到 `{blob_hash}`）⇒ 它会被逐字存进偏好，稍后 `analyze_region` 的 `compare_with_reference` 要用它解码参考图"))
    })?;
    if ctx.workspace.store().get(&parsed).is_err() {
        return Err(err_detail!(InvalidArgument, format!("blob_hash `{blob_hash}` 是合法格式，但**这个 blob 不在存储里** ⇒ 参考图存下来也永远比不了 ⇒ 先用 `render_region` / `export_png` 产出它")));
    }
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);
    let position = args.get("position").cloned().unwrap_or(Value::Null);
    let stored = write_set_preferences(
        ctx,
        &json!({"values": {
            "reference.blob_hash": blob_hash,
            "reference.opacity": opacity,
            "reference.position": position,
        }}),
    )?;
    Ok(json!({
        "ok": true,
        "reference": {"blob_hash": blob_hash, "opacity": opacity, "position": position},
        "stored": stored,
        "note": "参考图只记在偏好里 ⇒ 文档未被改动（换进程需重设；查看器据此叠一层半透明图）",
    }))
}

fn write_clear_reference(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let _ = args;
    let was_set = ctx
        .workspace
        .preferences(Some(&["reference.blob_hash".to_owned()]))
        .get("reference.blob_hash")
        .is_some_and(|value| !value.is_null());
    let stored = write_set_preferences(
        ctx,
        &json!({"values": {
            "reference.blob_hash": Value::Null,
            "reference.opacity": Value::Null,
            "reference.position": Value::Null,
        }}),
    )?;
    Ok(json!({
        "ok": true,
        "cleared": was_set,
        "stored": stored,
    }))
}

fn write_set_preferences(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let raw = require_object(args, "values")?;
    let values = raw.as_object().ok_or_else(|| {
        err_detail!(InvalidArgument, "values 必须是一个对象 {键: 值}")
    })?;
    let preferences = ctx.workspace.set_preferences(values)?;
    Ok(json!({
        "preferences": preferences,
        "persisted": ctx.workspace.is_file_backed(),
        "hint": "值为 null 表示**删除该键** ✓；这里是**合并** ✓，没提到的键不动 ✓",
    }))
}

fn write_revert_changeset(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let changeset_id = require_str(args, "changeset_id")?;
    let (targets, already_reverted) = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        let mut targets: Vec<(String, bool)> = Vec::new();
        let mut found: usize = 0;
        let skipped_history = 0usize;
        for atom in document.log().atoms() {
            if atom.changeset_id.as_deref() != Some(changeset_id.as_str()) {
                continue;
            }
            found += 1;
            targets.push((atom.id.clone(), false));
        }
        if found == 0 {
            return Err(err_detail!(ReferenceNotFound, format!("变更集 {changeset_id} 不存在（日志里没有属于它的原子）")));
        }
        (targets, skipped_history)
    };
    let (reverted_count, revert_changeset_id) = revert_changeset_atoms(ctx, &changeset_id)?;
    Ok(json!({
        "ok": true,
        "changeset_id": changeset_id,
        "reverted": reverted_count,
        "targets": targets.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
        "revert_changeset_id": revert_changeset_id,
        "skipped_history_atoms": already_reverted,
    }))
}

/// **笔迹路径编辑** ✓（设计 792 行：`path_edit`（split, merge, join, close, reverse, boolean,
fn write_begin_changeset(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    match ctx.workspace.begin_changeset(&ctx.doc_id, &ctx.session) {
        Some(changeset) => Ok(json!({"ok": true, "changeset_id": changeset, "open": true})),
        None => Err(err_detail!(PreconditionFailed, "本会话已经有一个打开的变更集：先 commit_changeset 或 abort_changeset".to_owned())),
    }
}

/// **Blob 三级生命周期与孤儿回收** ✓（设计 §6.3 ✓）。
fn write_blob_gc(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let dry_run = optional_bool(args, "dry_run").unwrap_or(true);
    let confirm = optional_bool(args, "confirm").unwrap_or(false);
    let demote = optional_bool(args, "demote").unwrap_or(false);
    let ttl_days = optional_count(args, "ttl_days")?.unwrap_or(7) as i64;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0);
    let report = ctx.workspace.blob_lifecycle(ttl_days, now_ms)?;
    if !dry_run && !confirm {
        return Err(err_detail!(InvalidArgument, "回收是不可逆的：需要 dry_run: false **与** confirm: true 同时给".to_owned()));
    }
    let mut response = json!({
        "ok": true,
        "dry_run": dry_run,
        "ttl_days": ttl_days,
        "documents_considered": report.documents_considered,
        "active": {"blobs": report.active_count, "bytes": report.active_bytes},
        "history": {"blobs": report.history_count, "bytes": report.history_bytes},
        "orphan": {"blobs": report.orphan_count, "bytes": report.orphan_bytes},
        "collectible": {"blobs": report.collectible.len(), "bytes": report.collectible_bytes},
        "hashes": {
            "active": report.active_hashes,
            "history": report.history_hashes,
            "orphan": report.orphan_hashes,
            "collectible": report.collectible,
        },
    });
    let (cold_count, cold_bytes) = ctx.workspace.store().cold_stats();
    response["cold"] = json!({"blobs": cold_count, "bytes": cold_bytes});
    if !dry_run {
        let (removed, freed) = ctx.workspace.collect_orphan_blobs(&report.collectible)?;
        response["removed"] = json!(removed);
        response["freed_bytes"] = json!(freed);
        if demote {
            let (moved, moved_bytes) = ctx.workspace.store().demote(
                &report
                    .history_hashes
                    .iter()
                    .filter_map(|text| text.parse::<yanshi_core::BlobHash>().ok())
                    .collect::<Vec<_>>(),
            )?;
            response["demoted"] = json!(moved);
            response["demoted_bytes"] = json!(moved_bytes);
            let (cold_count, cold_bytes) = ctx.workspace.store().cold_stats();
            response["cold"] = json!({"blobs": cold_count, "bytes": cold_bytes});
        }
        response["note"] = json!(
            "只删了已过 TTL 的孤儿 ✓；活跃与历史一律保留 ✓（设计 6.3 ✓）；降冷只移动历史级 ✓，读路径会自动回退到归档 ✓"
        );
    }
    Ok(response)
}

/// **把工具参数解析成原子** ✓（`submit_offline` 用 ✓）。
fn parse_offline_atoms(ctx: &ToolContext<'_>, args: &Value) -> Result<Vec<Atom>> {
    let entries = require_array(args, "atoms")?;
    if entries.is_empty() {
        return Err(err_detail!(InvalidArgument, "atoms 不能为空".to_owned()));
    }
    let mut atoms = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let kind_value = entry.get("kind").cloned().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("atoms[{index}] 缺少 kind"))
        })?;
        let kind: AtomKind = serde_json::from_value(kind_value).map_err(|error| {
            err_detail!(InvalidArgument, format!("atoms[{index}] 的 kind 无法识别：{error}"))
        })?;
        let payload = entry.get("payload").cloned().unwrap_or_else(|| json!({}));
        let actor = entry
            .get("actor")
            .and_then(Value::as_str)
            .unwrap_or(&ctx.actor)
            .to_owned();
        let session = entry
            .get("session")
            .and_then(Value::as_str)
            .unwrap_or(&ctx.session)
            .to_owned();
        atoms.push(Atom::new(kind, actor, session, payload));
    }
    Ok(atoms)
}

/// 把校验错误写成一句人看得懂的话 ✓（"分支对比"里要显示它 ✓）。
fn stash_reason(error: &YanshiError) -> String {
    match error.context.detail.as_deref() {
        Some(detail) => format!("{:?}：{detail}", error.code),
        None => format!("{:?}", error.code),
    }
}

/// **重连时提交离线期间的原子** ✓（设计 §12.4 ✓）。
fn write_submit_offline(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let atoms = parse_offline_atoms(ctx, args)?;
    let count = atoms.len();
    let validation = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        document.validate_batch(&atoms, &ctx.actor, ctx.owner)
    };
    match validation {
        Ok(()) => {
            let changeset = yanshi_core::Changeset::new_id();
            let results = ctx.workspace.commit_changeset(
                &ctx.doc_id,
                atoms,
                &ctx.actor,
                ctx.owner,
                changeset.clone(),
            )?;
            let seqs: Vec<u64> = results.iter().map(|result| result.seq).collect();
            Ok(json!({
                "ok": true,
                "stashed": false,
                "applied": results.len(),
                "changeset_id": changeset,
                "seqs": seqs,
            }))
        }
        Err(error) => {
            let reason = stash_reason(&error);
            let stash_id =
                ctx.workspace
                    .stash(&ctx.doc_id, &ctx.actor, &ctx.session, &reason, atoms)?;
            Ok(json!({
                "ok": true,
                "stashed": true,
                "applied": 0,
                "atoms": count,
                "stash_id": stash_id,
                "reason": reason,
            }))
        }
    }
}

/// **列出悬空变更集** ✓（§898 的"分支对比"要的素材 ✓）。
fn read_list_stashes(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let entries: Vec<Value> = ctx
        .workspace
        .stashes()
        .into_iter()
        .map(|stash| {
            json!({
                "stash_id": stash.id,
                "doc_id": stash.doc_id,
                "actor": stash.actor,
                "created_at": stash.created_at,
                "reason": stash.reason,
                "atoms": stash.atoms.len(),
                "blob_refs": stash.blob_refs.len(),
            })
        })
        .collect();
    Ok(json!({"ok": true, "stashes": entries, "count": entries.len()}))
}

/// **强制应用到当前 HEAD** ✓（§898 的第二种上层选择 ✓ —— 设计自己注明"**可能产生视觉错误**" ✓，
fn write_apply_stash(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let stash_id = require_str(args, "stash_id")?;
    let entry = ctx
        .workspace
        .stashes()
        .into_iter()
        .find(|stash| stash.id == stash_id)
        .cloned()
        .ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("悬空变更集 {stash_id} 不存在"))
        })?;
    {
        let document = ctx.workspace.document(&entry.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", entry.doc_id))
        })?;
        if let Err(error) = document.validate_batch(&entry.atoms, &ctx.actor, ctx.owner) {
            return Ok(json!({
                "ok": false,
                "applied": 0,
                "stash_id": stash_id,
                "reason": stash_reason(&error),
                "kept": true,
                "note": "重放仍然过不了校验 ⇒ 悬空变更集原样保留（不毁掉离线期间的工作）",
            }));
        }
    }
    let changeset = yanshi_core::Changeset::new_id();
    let results = ctx.workspace.commit_changeset(
        &entry.doc_id,
        entry.atoms.clone(),
        &ctx.actor,
        ctx.owner,
        changeset.clone(),
    )?;
    ctx.workspace.take_stash(&stash_id)?;
    Ok(json!({
        "ok": true,
        "applied": results.len(),
        "stash_id": stash_id,
        "changeset_id": changeset,
        "note": "按设计 12.4：强制应用可能产生视觉错误",
    }))
}

/// **丢弃悬空变更集** ✓（§898 的第一种上层选择 ✓）。
fn write_discard_stash(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let stash_id = require_str(_args, "stash_id")?;
    let taken = ctx.workspace.take_stash(&stash_id)?;
    match taken {
        Some(entry) => Ok(json!({
            "ok": true,
            "discarded": true,
            "stash_id": stash_id,
            "atoms": entry.atoms.len(),
            "blobs_kept": entry.blob_refs.len(),
        })),
        None => Err(err_detail!(ReferenceNotFound, format!("悬空变更集 {stash_id} 不存在"))),
    }
}

/// **重采样一个光栅对象** ✓（设计 777 的 `resample` ✓）。
fn write_resample(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let filter_name = optional_str(args, "filter").unwrap_or_else(|| "bilinear".to_owned());
    let filter = yanshi_core::resample::ResampleFilter::parse(&filter_name).ok_or_else(|| {
        err_detail!(InvalidArgument, format!("未知滤镜 {filter_name}（可用 nearest / bilinear）"))
    })?;
    let (data, source_width, source_height, source_hash) = {
        let state = document_state(ctx)?;
        let object = state.objects.get(object_id.as_str()).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在"))
        })?;
        if object.is_deleted() {
            return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 已删除")));
        }
        if object.object_type != ObjectType::RasterPatch {
            return Err(err_detail!(InvalidArgument, format!("resample 只作用于光栅对象（raster_patch）；{object_id} 的类型是 {:?}", object.object_type)));
        }
        let bitmap = object.data.get("bitmap").cloned().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("对象 {object_id} 没有 bitmap"))
        })?;
        let mime = bitmap
            .get("mime_type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if mime != "image/x-yanshi-raw" {
            return Err(err_detail!(InvalidArgument, format!("resample 只接受原始 RGBA 位图（image/x-yanshi-raw）；{object_id} 的是 {mime} —— 转码是另一件事，本工具不猜")));
        }
        let hash = bitmap
            .get("blob_hash")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err_detail!(InvalidArgument, format!("对象 {object_id} 的 bitmap 缺少 blob_hash"))
            })?
            .to_owned();
        let width = object
            .data
            .get("width")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        let height = object
            .data
            .get("height")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        if width == 0 || height == 0 {
            return Err(err_detail!(InvalidArgument, format!("对象 {object_id} 的 width/height 缺失或为 0")));
        }
        (object.data.clone(), width, height, hash)
    };
    let explicit_dimension = |key: &str| -> Result<Option<u32>> {
        match args.get(key).and_then(Value::as_u64) {
            None => Ok(None),
            Some(raw) => u32::try_from(raw).map(Some).map_err(|_| {
                err_detail!(InvalidArgument, format!("resample 的 {key} 是 {raw}，超过 u32 上限 {} ⇒ 不做（按 u32 回绕会得到一个完全不同的尺寸）", u32::MAX))
            }),
        }
    };
    let scale = args.get("scale").and_then(Value::as_f64);
    let explicit_w = explicit_dimension("width")?;
    let explicit_h = explicit_dimension("height")?;
    let (target_w, target_h) = match (explicit_w, explicit_h, scale) {
        (Some(w), Some(h), _) => (w, h),
        (None, None, Some(factor)) if factor > 0.0 => (
            ((source_width as f64 * factor).round() as u32).max(1),
            ((source_height as f64 * factor).round() as u32).max(1),
        ),
        _ => {
            return Err(err_detail!(InvalidArgument, "resample 需要 width 与 height，或 scale（二者之一，明确给 ✓）".to_owned()))
        }
    };
    const MAX_EDGE: u32 = 16_384;
    const MAX_PIXELS: u64 = 1 << 28;
    if target_w > MAX_EDGE || target_h > MAX_EDGE {
        return Err(err_detail!(InvalidArgument, format!("resample 目标 {target_w}×{target_h} 超过画布单边上限 {MAX_EDGE} ⇒ 这个尺寸必然 OOM，所以不做（要更大就分块）")));
    }
    let pixels = u64::from(target_w) * u64::from(target_h);
    if pixels > MAX_PIXELS {
        return Err(err_detail!(InvalidArgument, format!("resample 目标 {target_w}×{target_h} = {pixels} 像素，超过画布总像素上限 {MAX_PIXELS} ⇒ 这个尺寸必然 OOM，所以不做（要更大就分块）")));
    }
    if target_w == 0 || target_h == 0 {
        return Err(err_detail!(InvalidArgument, "目标尺寸不能为 0".to_owned()));
    }
    if target_w == source_width
        && target_h == source_height
        && filter == yanshi_core::resample::ResampleFilter::Nearest
    {
        return Err(err_detail!(PreconditionFailed, "同尺寸 + nearest 是恒等变换 ⇒ 不提交无意义的原子".to_owned()));
    }
    let source_hash: yanshi_core::BlobHash = source_hash.parse().map_err(|_| {
        err_detail!(InvalidArgument, "对象位图的 blob_hash 不是合法哈希".to_owned())
    })?;
    let source = ctx.workspace.store().get(&source_hash)?;
    let resampled = yanshi_core::resample::resample_rgba(
        &source,
        source_width,
        source_height,
        target_w,
        target_h,
        filter,
    )
    .ok_or_else(|| {
        err_detail!(InvalidArgument, format!("位图与尺寸不符：像素 {} 字节，声明 {source_width}×{source_height}（应为 {} 字节）", source.len(), source_width as usize * source_height as usize * 4))
    })?;
    let new_hash = ctx.workspace.store().put(&resampled)?;
    let mut new_data = data.clone();
    let region = data.get("region").cloned().unwrap_or_else(
        || json!({"x": 0.0, "y": 0.0, "w": source_width as f64, "h": source_height as f64}),
    );
    new_data["bitmap"] = json!({
        "blob_hash": new_hash.to_string(),
        "size": resampled.len(),
        "mime_type": "image/x-yanshi-raw",
    });
    new_data["width"] = json!(target_w);
    new_data["height"] = json!(target_h);
    new_data["region"] = json!({
        "x": region.get("x").and_then(Value::as_f64).unwrap_or(0.0),
        "y": region.get("y").and_then(Value::as_f64).unwrap_or(0.0),
        "w": target_w as f64,
        "h": target_h as f64,
    });
    new_data["resampled_from"] = json!({
        "blob_hash": source_hash.to_string(),
        "width": source_width,
        "height": source_height,
        "filter": filter.name(),
    });
    let result = ctx.commit(
        AtomKind::Supersede,
        json!({"object_id": object_id, "data": new_data, "type": "raster_patch"}),
    )?;
    let bbox = Bbox::new(0.0, 0.0, target_w as f64, target_h as f64);
    let mut value = finish_mutation(ctx, &result, Some(bbox))?;
    value["object_id"] = json!(object_id);
    value["blob_hash"] = json!(new_hash.to_string());
    value["source"] = json!({"width": source_width, "height": source_height, "blob_hash": source_hash.to_string()});
    value["target"] = json!({"width": target_w, "height": target_h});
    value["filter"] = json!(filter.name());
    Ok(value)
}

/// **解决采样性替换冲突** ✓（设计 12.3 ✓ —— 设计把它写得非常明确 ✓，这一节是全篇最清楚的之一 ✓）。
fn write_resolve_conflict(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let resolution = require_str(args, "resolution")?;
    const RESOLUTIONS: [&str; 4] = ["keep_ours", "keep_theirs", "discard", "merge"];
    if !RESOLUTIONS.contains(&resolution.as_str()) {
        return Err(err_detail!(InvalidArgument, format!("未知的 resolution {resolution}（可用：{}）", RESOLUTIONS.join(" / "))));
    }
    let conflict_layer_id = match optional_str(args, "conflict_layer_id") {
        Some(id) => id,
        None => {
            let state = document_state(ctx)?;
            let found: Vec<String> = state
                .alive_layers()
                .iter()
                .filter(|layer| {
                    layer
                        .metadata
                        .get("conflict")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                })
                .map(|layer| layer.id.clone())
                .collect();
            match found.len() {
                1 => found[0].clone(),
                0 => {
                    return Err(err_detail!(ReferenceNotFound, "找不到冲突图层（metadata.conflict = true 的图层）".to_owned()))
                }
                _ => {
                    return Err(err_detail!(InvalidArgument, format!("有 {} 个冲突图层，请用 conflict_layer_id 指明（不猜 ✗）", found.len())))
                }
            }
        }
    };
    let (ours, our_objects) = {
        let state = document_state(ctx)?;
        if !state.layers.contains_key(conflict_layer_id.as_str()) {
            return Err(err_detail!(ReferenceNotFound, format!("冲突图层 {conflict_layer_id} 不存在")));
        }
        let objects: Vec<String> = state
            .objects
            .values()
            .filter(|object| !object.is_deleted() && object.layer_id == conflict_layer_id)
            .map(|object| object.id.clone())
            .collect();
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        let atoms: Vec<(String, AtomKind, Value)> = document
            .log()
            .iter()
            .filter(|atom| atom.actor != yanshi_core::conflict::CONFLICT_ACTOR)
            .filter(|atom| {
                atom.payload.get("layer_id").and_then(Value::as_str)
                    == Some(conflict_layer_id.as_str())
            })
            .map(|atom| (atom.id.clone(), atom.kind, atom.payload.clone()))
            .collect();
        (atoms, objects)
    };
    let opponent = optional_str(args, "opponent_atom_id");
    let formal = optional_str(args, "formal_layer_id");
    if matches!(resolution.as_str(), "keep_ours" | "discard") && opponent.is_none() {
        return Err(err_detail!(InvalidArgument, format!("{resolution} 需要 opponent_atom_id（冲突错误里带的是哪个原子 ✓）")));
    }
    if resolution == "keep_ours" && formal.is_none() {
        return Err(err_detail!(InvalidArgument, "keep_ours 需要 formal_layer_id：我们的对象要移回哪个正式图层".to_owned()));
    }
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let mut moved = 0usize;
    let mut tombstoned = 0usize;
    let mut reverted_opponent = false;
    let mut failure: Option<YanshiError> = None;
    if resolution == "keep_theirs" || resolution == "discard" {
        for object_id in &our_objects {
            if let Err(error) = ctx.commit(AtomKind::Tombstone, json!({ "object_id": object_id })) {
                failure = Some(error);
                break;
            }
        }
        if failure.is_none() {
            for (atom_id, _, _) in &ours {
                match ctx.commit(AtomKind::Revert, json!({ "target": atom_id })) {
                    Ok(_) => tombstoned += 1,
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
        }
    } else if resolution == "keep_ours" {
        let formal = formal.clone().unwrap_or_default();
        for object_id in &our_objects {
            match ctx.commit(
                AtomKind::SetProperty,
                json!({"object_id": object_id, "key": "layer_id", "value": formal}),
            ) {
                Ok(_) => moved += 1,
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        if failure.is_none() {
            let object_ids: std::collections::BTreeSet<&String> = our_objects.iter().collect();
            for (atom_id, kind, payload) in &ours {
                let created_object = payload
                    .get("object_id")
                    .and_then(Value::as_str)
                    .map(|id| object_ids.contains(&id.to_owned()))
                    .unwrap_or(false);
                if created_object {
                    continue;
                }
                let mut moved_payload = payload.clone();
                moved_payload["layer_id"] = json!(formal);
                match ctx.commit(*kind, moved_payload) {
                    Ok(_) => {
                        moved += 1;
                        if let Err(error) =
                            ctx.commit(AtomKind::Revert, json!({ "target": atom_id }))
                        {
                            failure = Some(error);
                            break;
                        }
                    }
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
        }
    }
    if failure.is_none() && matches!(resolution.as_str(), "keep_ours" | "discard") {
        if let Some(target) = opponent.clone() {
            match ctx.commit(AtomKind::Revert, json!({ "target": target })) {
                Ok(_) => reverted_opponent = true,
                Err(error) => failure = Some(error),
            }
        }
    }
    if failure.is_none() {
        match ctx.commit(
            AtomKind::Tombstone,
            json!({ "layer_id": conflict_layer_id }),
        ) {
            Ok(_) => {}
            Err(error) => failure = Some(error),
        }
    }
    ctx.changeset = previous;
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(json!({
        "ok": true,
        "resolution": resolution,
        "conflict_layer_id": conflict_layer_id,
        "our_submissions": ours.len(),
        "our_objects": our_objects.len(),
        "moved_to_formal": moved,
        "tombstoned_ours": tombstoned,
        "reverted_opponent": reverted_opponent,
        "changeset_id": changeset,
    }))
}

/// **开始一个事务** ✓（设计 777 ✓；设计只给了名字 ⇒ 语义见 `Workspace::transactions` 的说明 ✓）。
fn write_begin_transaction(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    match ctx.workspace.begin_transaction(&ctx.doc_id, &ctx.session) {
        Some(changeset) => Ok(json!({"ok": true, "changeset_id": changeset, "transaction": true})),
        None => Err(err_detail!(PreconditionFailed, "本会话已经有一个打开的变更集或事务：先 commit/abort 收尾".to_owned())),
    }
}

/// **收尾当前事务** ✓：原子保留 ✓，且它们同属一个变更集 ⇒ 可作为一组撤销 ✓。
fn write_commit_transaction(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let Some(changeset) = ctx.workspace.transaction(&ctx.doc_id, &ctx.session) else {
        return Err(err_detail!(PreconditionFailed, "本会话没有打开的事务（先 begin_transaction）".to_owned()));
    };
    let atoms = changeset_atom_count(ctx, &changeset)?;
    ctx.workspace.close_transaction(&ctx.doc_id, &ctx.session);
    Ok(json!({"ok": true, "changeset_id": changeset, "atoms": atoms, "transaction": false}))
}

/// **收尾当前变更集** ✓：原子**保留** ✓，只是此后不再并入 ✓。
fn write_commit_changeset(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let Some(changeset) = ctx.workspace.close_changeset(&ctx.doc_id, &ctx.session) else {
        return Err(err_detail!(PreconditionFailed, "本会话没有打开的变更集（先 begin_changeset）".to_owned()));
    };
    let atoms = changeset_atom_count(ctx, &changeset)?;
    Ok(json!({"ok": true, "changeset_id": changeset, "atoms": atoms, "open": false}))
}

/// **放弃当前变更集** ✓：把它里面的原子**整体撤销** ✓，然后关闭 ✓。
fn write_abort_changeset(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let Some(changeset) = ctx.workspace.close_changeset(&ctx.doc_id, &ctx.session) else {
        return Err(err_detail!(PreconditionFailed, "本会话没有打开的变更集（先 begin_changeset）".to_owned()));
    };
    let (reverted, revert_changeset_id) = revert_changeset_atoms(ctx, &changeset)?;
    Ok(
        json!({"ok": true, "changeset_id": changeset, "reverted": reverted,
              "revert_changeset_id": revert_changeset_id, "open": false}),
    )
}

/// 数一个变更集里有多少条原子 ✓（只读 ✓）。
fn changeset_atom_count(ctx: &ToolContext<'_>, changeset_id: &str) -> Result<usize> {
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    Ok(document
        .log()
        .iter()
        .filter(|atom| atom.changeset_id.as_deref() == Some(changeset_id))
        .count())
}

/// **撤销一个变更集里的全部原子** ✓ —— `revert_changeset` 与 `abort_changeset` 共用这一份 ✓。
fn revert_changeset_atoms(
    ctx: &mut ToolContext<'_>,
    changeset_id: &str,
) -> Result<(usize, yanshi_core::ChangesetId)> {
    let targets: Vec<String> = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        document
            .log()
            .iter()
            .filter(|atom| atom.changeset_id.as_deref() == Some(changeset_id))
            .filter(|atom| !atom.kind.is_collab())
            .map(|atom| atom.id.clone())
            .collect()
    };
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let mut reverted = 0usize;
    let mut failure: Option<YanshiError> = None;
    for target in &targets {
        match ctx.commit(AtomKind::Revert, json!({ "target": target })) {
            Ok(_) => reverted += 1,
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    ctx.changeset = previous;
    match failure {
        Some(error) => Err(error),
        None => Ok((reverted, changeset)),
    }
}

/// **列出变更集** ✓（设计 793 的 `revert_changeset` 要撤销的对象）。
fn write_path_edit(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let op = require_str(args, "op")?;
    let object_id = require_str(args, "object_id")?;
    match op.as_str() {
        "reverse" | "close" => {}
        "join" | "merge" => {}
        "split" => {}
        "convert_to_shape" => {
            return write_convert_to_shape(ctx, args);
        }
        "boolean" => {
            return write_path_boolean(ctx, args);
        }
        "convert_to_path" => {
            return write_convert_to_path(ctx, args);
        }
        other => {
            return Err(err_detail!(InvalidArgument, format!("未知的 path_edit 算子 {other}（已实现：reverse / close / join / merge / split / convert_to_path / convert_to_shape / boolean）")));
        }
    }

    if op == "split" {
        return write_path_split(ctx, args);
    }

    let (object_type, mut points, data) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在")));
        };
        match object.object_type {
            yanshi_core::ObjectType::Stroke => {
                let points: Vec<Value> = object
                    .data
                    .get("points")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                (object.object_type, points, object.data.clone())
            }
            yanshi_core::ObjectType::Path => {
                let nodes: Vec<Value> = object
                    .data
                    .get("nodes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                (object.object_type, nodes, object.data.clone())
            }
            _ => {
                return Err(err_detail!(InvalidArgument, format!("{object_id} 既不是笔迹也不是路径（path_edit 作用于它们的点/节点）")))
            }
        }
    };
    let is_path = object_type == yanshi_core::ObjectType::Path;
    if points.is_empty() {
        return Err(err_detail!(InvalidArgument, if is_path { format!("{object_id} 没有 nodes") } else { format!("{object_id} 没有 points") }));
    }

    match op.as_str() {
        "reverse" => {
            if is_path {
                points.reverse();
                for node in points.iter_mut() {
                    if let Some(map) = node.as_object_mut() {
                        let (incoming, outgoing) = (
                            map.get("in").cloned().unwrap_or(json!([0.0, 0.0])),
                            map.get("out").cloned().unwrap_or(json!([0.0, 0.0])),
                        );
                        map.insert("in".to_owned(), outgoing);
                        map.insert("out".to_owned(), incoming);
                    }
                }
            } else {
                points.reverse();
            }
            let mut data = data;
            let key = if is_path { "nodes" } else { "points" };
            data[key] = json!(points);
            let result = ctx.commit(
                AtomKind::Supersede,
                json!({"object_id": object_id, "data": data}),
            )?;
            let head = result.head_seq;
            return Ok(json!({"ok": true, "op": "reverse", "object_id": object_id,
                             "kind": if is_path { "path" } else { "stroke" },
                             "count": points.len(), "head": head}));
        }
        "close" => {
            if is_path {
                let already = data.get("closed").and_then(Value::as_bool).unwrap_or(false);
                if already {
                    return Ok(json!({"ok": true, "op": "close", "object_id": object_id,
                                     "kind": "path", "closed": true, "changed": false}));
                }
                let mut data = data;
                data["closed"] = json!(true);
                let result = ctx.commit(
                    AtomKind::Supersede,
                    json!({"object_id": object_id, "data": data}),
                )?;
                let head = result.head_seq;
                return Ok(json!({"ok": true, "op": "close", "object_id": object_id,
                                 "kind": "path", "closed": true, "changed": true, "head": head}));
            }
            let already = points.len() >= 2 && points.first() == points.last();
            if already {
                return Ok(json!({"ok": true, "op": "close", "object_id": object_id,
                                 "kind": "stroke", "closed": true, "changed": false}));
            }
            let first = points[0].clone();
            points.push(first);
            let mut data = data;
            data["points"] = json!(points);
            let result = ctx.commit(
                AtomKind::Supersede,
                json!({"object_id": object_id, "data": data}),
            )?;
            let head = result.head_seq;
            return Ok(json!({"ok": true, "op": "close", "object_id": object_id,
                             "kind": "stroke", "closed": true, "changed": true,
                             "count": points.len(), "head": head}));
        }
        _ => {}
    }

    let is_merge = op == "merge";
    let other_id = require_str(args, "other_id")?;
    if other_id == object_id {
        return Err(err_detail!(InvalidArgument, "join 的两个对象不能是同一个".to_owned()));
    }
    let other_points: Vec<Value> = {
        let state = document_state(ctx)?;
        let Some(other) = state.objects.get(other_id.as_str()) else {
            return Err(err_detail!(ReferenceNotFound, format!("对象 {other_id} 不存在")));
        };
        if other.object_type != object_type {
            return Err(err_detail!(InvalidArgument, format!("{other_id} 与 {object_id} 不是同一类对象（join 要求同类：笔迹接笔迹、路径接路径）")));
        }
        if !matches!(
            other.object_type,
            yanshi_core::ObjectType::Stroke | yanshi_core::ObjectType::Path
        ) {
            return Err(err_detail!(InvalidArgument, format!("{other_id} 既不是笔迹也不是路径")));
        }
        let key = if other.object_type == yanshi_core::ObjectType::Path {
            "nodes"
        } else {
            "points"
        };
        other
            .data
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    if other_points.is_empty() {
        return Err(err_detail!(InvalidArgument, format!("{other_id} 没有 points")));
    }
    let mut other_nodes = other_points;
    let deduped = {
        let same_point = match (points.last(), other_nodes.first()) {
            (Some(last), Some(first)) => {
                let (ax, ay) = if is_path {
                    node_xy(last)
                } else {
                    point_xy(last)
                };
                let (bx, by) = if is_path {
                    node_xy(first)
                } else {
                    point_xy(first)
                };
                (ax - bx).abs() <= 1e-6 && (ay - by).abs() <= 1e-6
            }
            _ => false,
        };
        if same_point && other_nodes.len() > 1 {
            other_nodes.remove(0);
            true
        } else {
            false
        }
    };
    let joined = points.len() + other_nodes.len();
    let seam = points.len();
    points.extend(other_nodes);
    if is_merge {
        if !is_path {
            return Err(err_detail!(InvalidArgument, "merge 只作用于路径（笔迹没有控制柄，接缝无从平滑；请用 join）".to_owned()));
        }
        let (sx, sy) = node_xy(&points[seam - 1]);
        let (nx, ny) = node_xy(&points[seam]);
        let chord = ((nx - sx).powi(2) + (ny - sy).powi(2)).sqrt();
        let scale = chord / 3.0;
        let (px, py) = if seam >= 2 {
            node_xy(&points[seam - 2])
        } else {
            (sx - (nx - sx), sy - (ny - sy))
        };
        let (qx, qy) = if seam + 1 < points.len() {
            node_xy(&points[seam + 1])
        } else {
            (nx + (nx - sx), ny + (ny - sy))
        };
        let incoming = normalize_dir(sx - px, sy - py);
        let outgoing = normalize_dir(qx - nx, qy - ny);
        if let Some(map) = points[seam - 1].as_object_mut() {
            map.insert(
                "out".to_owned(),
                json!([incoming.0 * scale, incoming.1 * scale]),
            );
        }
        if let Some(map) = points[seam].as_object_mut() {
            map.insert(
                "in".to_owned(),
                json!([-outgoing.0 * scale, -outgoing.1 * scale]),
            );
        }
    }
    let mut data = data;
    let key = if is_path { "nodes" } else { "points" };
    data[key] = json!(points);
    let changeset = yanshi_core::Changeset::new_id();
    let previous_changeset = ctx.changeset.replace(changeset.clone());
    let updated = ctx.commit(
        AtomKind::Supersede,
        json!({"object_id": object_id, "data": data}),
    );
    let removed = updated
        .as_ref()
        .ok()
        .map(|_| ctx.commit(AtomKind::Tombstone, json!({ "object_id": other_id })));
    ctx.changeset = previous_changeset;
    let updated = updated?;
    let removed = removed.expect("接上成功后才 tombstone 第二条")?;
    Ok(
        json!({"ok": true, "op": op, "object_id": object_id, "joined_from": other_id,
              "points": joined, "seam_deduplicated": deduped, "changeset_id": changeset,
              "head": updated.head_seq.max(removed.head_seq)}),
    )
}

fn write_move_object(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let mut payload = json!({ "object_id": object_id });
    if let Some(delta) = args.get("delta") {
        let dx = delta.get("dx").and_then(Value::as_f64).unwrap_or(0.0);
        let dy = delta.get("dy").and_then(Value::as_f64).unwrap_or(0.0);
        payload["delta"] = json!({"dx": dx, "dy": dy});
        let (dx, dy) = (
            delta.get("dx").and_then(Value::as_f64).unwrap_or(0.0),
            delta.get("dy").and_then(Value::as_f64).unwrap_or(0.0),
        );
        payload["transform"] = json!({"matrix": [1.0, 0.0, 0.0, 1.0, dx, dy], "pivot": [0.0, 0.0]});
    }
    if let Some(transform) = args.get("transform") {
        payload["transform"] = transform.clone();
    }
    if payload.get("transform").is_none() {
        return Err(err_detail!(InvalidArgument, "move_object 需要 delta 或 transform"));
    }
    let result = ctx.commit(AtomKind::Move, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

fn write_tombstone(ctx: &mut ToolContext<'_>, args: &Value, key: &str) -> Result<Value> {
    let id = require_str(args, key)?;
    let result = ctx.commit(AtomKind::Tombstone, json!({ key: id }))?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

fn write_history_atom(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    kind: AtomKind,
    key: &str,
) -> Result<Value> {
    let target = require_str(args, key)?;
    if kind == AtomKind::Revert {
        guard_revert_missing_historical_blob(ctx, &target)?;
    }
    let result = ctx.commit(kind, json!({ "target": target }))?;
    let region = region_of(&result);
    let mut receipt = finish_mutation(ctx, &result, region)?;
    if kind == AtomKind::Revert {
        if let Some((bake_seq, note)) = bake_fold_note_for_revert(ctx, &target) {
            receipt["bake_folded"] = json!(true);
            receipt["bake_atom_seq"] = json!(bake_seq);
            receipt["bake_note"] = json!(note);
        }
    }
    Ok(receipt)
}

fn write_cancel_job(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let job_id = require_str(args, "job_id")?;
    let document = ctx.workspace.document_mut(&ctx.doc_id)?;
    let status = document.jobs_mut().cancel(&job_id, ctx.now)?;
    Ok(json!({"job_id": job_id, "status": status}))
}

/// **看在飞的变更操作** ✓（外部测试报告 P1）。
fn read_get_inflight(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let registry = ctx.workspace.inflight();
    let wanted = optional_str(args, "doc_id").unwrap_or_else(|| ctx.doc_id.clone());
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &wanted)?;
    let inflight = if wanted == "*" {
        registry.list()
    } else {
        registry.status(&wanted).into_iter().collect()
    };
    Ok(json!({
        "ok": true,
        "doc_id": wanted,
        "inflight": inflight,
        "count": inflight.len(),
        "begun": registry.begun(),
        "rejected": registry.rejected(),
        "cancel_requests": registry.cancel_requests(),
    }))
}

/// **请求取消在飞的变更操作** ✓（外部测试报告 P1）。
fn write_cancel_operation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    if !ctx.role.can_edit() {
        return Err(err_detail!(PermissionDenied, format!("该 token 的角色是 {} ⇒ 不允许取消别人的操作（读类查询不受限）", ctx.role.as_str())));
    }
    let wanted = optional_str(args, "doc_id").unwrap_or_else(|| ctx.doc_id.clone());
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &wanted)?;
    let info = match ctx.inflight_op() {
        Some(op) if op.doc_id() == wanted => {
            op.request_cancel();
            Some(op.info(yanshi_core::now_ms()))
        }
        _ => ctx.workspace.inflight().request_cancel(&wanted),
    };
    let cancelled = info.is_some();
    Ok(json!({
        "ok": true,
        "doc_id": wanted,
        "cancelled": cancelled,
        "inflight": info,
        "note": if cancelled {
            "取消请求已受理：它是**协作式**的 ⇒ 操作会在下一个安全点停手（不再提交新的原子；batch 会整体回滚）"
        } else {
            "该文档上当前没有在飞的变更操作 ⇒ 无需取消"
        },
    }))
}

/// **`set_layer_blend`**（AI 画家需求 P1-4 ✓）：**薄包装** ✓ ——
fn load_brush_json(ctx: &ToolContext<'_>, brush_name: &str) -> Result<(String, Value)> {
    let (name, _brush) = load_brush(ctx.workspace, brush_name)?;
    let source = ctx.workspace.resolve_asset("brush", &name)?;
    let text = std::fs::read_to_string(&source).map_err(|error| {
        err_detail!(ReferenceNotFound, format!("读不到笔刷 {}：{error}", source.display()))
    })?;
    let data: Value = serde_json::from_str(&text).map_err(|error| {
        err_detail!(InvalidArgument, format!("{name} 不是合法的 .myb JSON：{error}"))
    })?;
    Ok((name, data))
}

/// 把改好的 `.myb` JSON 写回工作区缓存（`import_asset(overwrite)` ⇒ 预设覆盖内置；
fn persist_brush_json(ctx: &mut ToolContext<'_>, name: &str, data: &Value) -> Result<Value> {
    let bytes = serde_json::to_vec_pretty(data).map_err(|error| {
        err_detail!(PreconditionFailed, format!("{name} 的笔刷 JSON 序列化失败 ⇒ 未写入任何字节：{error}"))
    })?;
    write_import_asset(
        ctx,
        &json!({
            "kind": "brush",
            "name": name,
            "data_base64": crate::base64::encode(&bytes),
            "overwrite": true,
        }),
    )
}

/// **`get_brush_dynamics`**：把一支笔的**全部**动力学读出来 —— 66 项设置的
fn read_get_brush_dynamics(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let brush_name = require_str(args, "brush")?;
    let format = optional_str(args, "format").unwrap_or_else(|| "json".to_string());
    let (name, brush) = load_brush(ctx.workspace, &brush_name)?;
    if format == "myb" {
        let text = hokusai::myb::to_string_pretty(&brush).map_err(|error| {
            err_detail!(PreconditionFailed, format!("{name} 序列化 .myb 失败：{error}"))
        })?;
        return Ok(json!({
            "ok": true,
            "brush": name,
            "format": "myb",
            "myb": text,
            "note": "完整 .myb（含未知设置/输入的无损保留）；base_value 是解析时补过 libmypaint 缺省后的有效值",
        }));
    }
    if format != "json" {
        return Err(err_detail!(InvalidArgument, format!("format 只支持 json（缺省）/ myb（给了 {format}）")));
    }
    let points_json = |points: &[(f32, f32)]| -> Value {
        json!(points
            .iter()
            .map(|(x, y)| json!([x, y]))
            .collect::<Vec<_>>())
    };
    let mut settings = serde_json::Map::new();
    let mut with_inputs = 0usize;
    for setting in hokusai::BrushSetting::ALL {
        let value = brush.get(*setting);
        let mut inputs = serde_json::Map::new();
        for mapping in &value.inputs {
            inputs.insert(
                mapping.input.cname().to_string(),
                points_json(&mapping.points),
            );
        }
        if !inputs.is_empty() {
            with_inputs += 1;
        }
        let mut unknown_inputs = serde_json::Map::new();
        for (input_name, points) in &value.unknown_inputs {
            unknown_inputs.insert(input_name.clone(), points_json(points));
        }
        settings.insert(
            setting.cname().to_string(),
            json!({
                "base_value": value.base_value,
                "inputs": inputs,
                "unknown_inputs": unknown_inputs,
            }),
        );
    }
    let mut unknown_settings = serde_json::Map::new();
    for (setting_name, unknown) in &brush.unknown_settings {
        let mut inputs = serde_json::Map::new();
        for (input_name, points) in &unknown.inputs {
            inputs.insert(input_name.clone(), points_json(points));
        }
        unknown_settings.insert(
            setting_name.clone(),
            json!({"base_value": unknown.base_value, "inputs": inputs}),
        );
    }
    Ok(json!({
        "ok": true,
        "brush": name,
        "format": "json",
        "count": settings.len(),
        "with_inputs": with_inputs,
        "settings": settings,
        "unknown_settings": unknown_settings,
        "note": "inputs 里的点是 [输入值, 偏移]（原始偏移，不是倍率）；unknown_inputs / unknown_settings 是引擎不认识、只保留不求值的部分",
    }))
}

/// **`set_brush_curve`**：写任意一条 `{设置} × {输入}` 曲线（原始偏移口径）。
fn write_set_brush_curve(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let brush_name = require_str(args, "brush")?;
    let setting_name = require_str(args, "setting")?;
    let input_name = require_str(args, "input")?;
    let setting = hokusai::BrushSetting::from_cname(&setting_name).ok_or_else(|| {
        err_detail!(InvalidArgument, format!("未知笔刷设置 {setting_name} ⇒ 用 get_brush_dynamics 看全部 {} 项规范名", hokusai::BrushSetting::ALL.len()))
    })?;
    if hokusai::BrushInput::from_cname(&input_name).is_none() {
        let known: Vec<&str> = hokusai::BrushInput::ALL.iter().map(|i| i.cname()).collect();
        return Err(err_detail!(InvalidArgument, format!("未知输入 {input_name} ⇒ 已知输入共 {} 个：{}", known.len(), known.join(" / "))));
    }
    let raw_points = args
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            err_detail!(InvalidArgument, "points 必须是 [[输入值, 偏移], …] 数组".to_string())
        })?;
    if raw_points.is_empty() {
        return Err(err_detail!(InvalidArgument, "points 至少要有一个点".to_string()));
    }
    let mut points: Vec<(f64, f64)> = Vec::with_capacity(raw_points.len());
    for (index, pair) in raw_points.iter().enumerate() {
        let pair = pair.as_array().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("points[{index}] 必须是 [输入值, 偏移]"))
        })?;
        let (Some(x), Some(y)) = (
            pair.first().and_then(Value::as_f64),
            pair.get(1).and_then(Value::as_f64),
        ) else {
            return Err(err_detail!(InvalidArgument, format!("points[{index}] 必须是 [数字, 数字]")));
        };
        if !x.is_finite() || !y.is_finite() {
            return Err(err_detail!(InvalidArgument, format!("points[{index}] 必须是有限数字")));
        }
        points.push((x, y));
    }
    points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let (name, mut data) = load_brush_json(ctx, &brush_name)?;
    let (_, parsed) = load_brush(ctx.workspace, &brush_name)?;
    let Some(settings) = data.get_mut("settings").and_then(Value::as_object_mut) else {
        return Err(err_detail!(InvalidArgument, "这份 .myb 里没有 settings 对象".to_string()));
    };
    let entry = settings
        .entry(setting_name.clone())
        .or_insert_with(|| json!({"base_value": parsed.get(setting).base_value, "inputs": {}}));
    if entry.get("inputs").is_none() {
        entry["inputs"] = json!({});
    }
    let Some(inputs) = entry.get_mut("inputs").and_then(Value::as_object_mut) else {
        return Err(err_detail!(InvalidArgument, format!("settings.{setting_name} 里没有 inputs 对象")));
    };
    let created = !inputs.contains_key(&input_name);
    inputs.insert(
        input_name.clone(),
        json!(points
            .iter()
            .map(|(x, y)| json!([x, y]))
            .collect::<Vec<_>>()),
    );
    let imported = persist_brush_json(ctx, &name, &data)?;
    Ok(json!({
        "ok": true,
        "brush": name,
        "setting": setting_name,
        "input": input_name,
        "created_input": created,
        "points_written": points.len(),
        "imported": imported,
        "note": "写的是原始偏移（.myb 原生口径）；改的是工作区缓存里的同名笔刷（预设覆盖内置）；读回用 get_brush_dynamics",
    }))
}

/// **`apply_curve_preset`**：一键套用命名曲线形状（倍率口径，快速通道）。
fn write_apply_curve_preset(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    const SHAPES: [(&str, &[(f64, f64)]); 6] = [
        ("linear", &[(0.0, 0.5), (1.0, 1.0)]),
        ("soft", &[(0.0, 0.3), (0.5, 0.8), (1.0, 1.5)]),
        ("hard", &[(0.0, 0.8), (0.5, 1.1), (1.0, 1.2)]),
        ("ease-in", &[(0.0, 0.2), (0.5, 0.55), (1.0, 1.5)]),
        ("ease-out", &[(0.0, 0.8), (0.5, 1.3), (1.0, 1.5)]),
        (
            "s-curve",
            &[
                (0.0, 0.25),
                (0.25, 0.45),
                (0.5, 0.85),
                (0.75, 1.25),
                (1.0, 1.5),
            ],
        ),
    ];
    const TARGETS: [&str; 7] = [
        "size_pressure",
        "opacity_pressure",
        "tilt_size",
        "size_speed",
        "opacity_speed",
        "opacity_multiply_pressure",
        "smudge_stroke",
    ];
    let brush_name = require_str(args, "brush")?;
    let shape_name = require_str(args, "shape")?;
    let shape_key = if shape_name == "ease-in-out" {
        "s-curve"
    } else {
        shape_name.as_str()
    };
    let Some((_, knots)) = SHAPES.iter().find(|(name, _)| *name == shape_key) else {
        let known: Vec<&str> = SHAPES.iter().map(|(name, _)| *name).collect();
        return Err(err_detail!(InvalidArgument, format!("未知曲线形状 {shape_name} ⇒ 可用：{}（另别名 ease-in-out = s-curve）", known.join(" / "))));
    };
    let target = optional_str(args, "target").unwrap_or_else(|| "size_pressure".to_string());
    if !TARGETS.contains(&target.as_str()) {
        return Err(err_detail!(InvalidArgument, format!("target 必须是七个语义键之一（{}）；任意 {{设置}}_{{输入}} 曲线用 set_brush_curve", TARGETS.join(" / "))));
    }
    let points: Vec<Value> = knots.iter().map(|(x, y)| json!([x, y])).collect();
    let applied = write_set_brush_dynamics(
        ctx,
        &json!({"brush": brush_name, "curve": { target.as_str(): points }}),
    )?;
    Ok(json!({
        "ok": true,
        "brush": applied["brush"],
        "shape": shape_key,
        "target": target,
        "points": points,
        "applied": applied["applied"],
        "note": "形状是倍率点列，已按 set_brush_dynamics 的口径（ln 转换）写进工作区缓存；精细调整用 set_brush_curve / set_brush_dynamics",
    }))
}

/// **`set_brush_dynamics`**（AI 画家需求 P1-7 ✓）：把"倍率曲线"写进工作区缓存里的一份 `.myb` ✓。
fn write_set_brush_dynamics(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let brush_name = require_str(args, "brush")?;
    let curve = require_object(args, "curve")?;
    let (name, _brush) = load_brush(ctx.workspace, &brush_name)?;
    let source = ctx.workspace.resolve_asset("brush", &name)?;
    let text = std::fs::read_to_string(&source).map_err(|error| {
        err_detail!(ReferenceNotFound, format!("读不到笔刷 {}：{error}", source.display()))
    })?;
    let mut data: Value = serde_json::from_str(&text).map_err(|error| {
        err_detail!(InvalidArgument, format!("{name} 不是合法的 .myb JSON：{error}"))
    })?;
    const MAPPING: [(&str, &str, &str); 7] = [
        ("size_pressure", "radius_logarithmic", "pressure"),
        ("opacity_pressure", "opaque", "pressure"),
        ("tilt_size", "radius_logarithmic", "tilt_declination"),
        ("size_speed", "radius_logarithmic", "speed1"),
        ("opacity_speed", "opaque", "speed1"),
        ("opacity_multiply_pressure", "opaque_multiply", "pressure"),
        ("smudge_stroke", "smudge", "stroke"),
    ];
    let mut applied: Vec<Value> = Vec::new();
    for (key, setting, input) in MAPPING {
        let Some(knots) = curve.get(key).and_then(Value::as_array) else {
            continue;
        };
        let mut points: Vec<Value> = Vec::new();
        for pair in knots {
            let Some(pair) = pair.as_array() else {
                continue;
            };
            let (Some(at), Some(factor)) = (
                pair.first().and_then(Value::as_f64),
                pair.get(1).and_then(Value::as_f64),
            ) else {
                return Err(err_detail!(InvalidArgument, format!("{key} 的每一项都应当是 [输入值, 倍率]")));
            };
            if factor <= 0.0 {
                return Err(err_detail!(InvalidArgument, format!("{key} 的倍率必须 > 0（收到 {factor}）")));
            }
            points.push(json!([at, factor.ln()]));
        }
        if points.is_empty() {
            return Err(err_detail!(InvalidArgument, format!("{key} 一个点都没有 ⇒ 曲线没意义")));
        }
        let Some(settings) = data.get_mut("settings").and_then(Value::as_object_mut) else {
            return Err(err_detail!(InvalidArgument, "这份 .myb 里没有 settings 对象".to_string()));
        };
        let entry = settings
            .entry(setting.to_string())
            .or_insert_with(|| json!({"base_value": 0.0, "inputs": {}}));
        let Some(inputs) = entry.get_mut("inputs").and_then(Value::as_object_mut) else {
            return Err(err_detail!(InvalidArgument, format!("settings.{setting} 里没有 inputs 对象")));
        };
        inputs.insert(input.to_string(), Value::Array(points));
        applied.push(json!({"curve": key, "setting": setting, "input": input}));
    }
    {
        let rest: Vec<(String, Value)> = curve
            .as_object()
            .map(|o| {
                o.iter()
                    .filter(|(k, _)| !MAPPING.iter().any(|(key, _, _)| key == &k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for (key, knots) in rest {
            let mut splits = key.match_indices('_').map(|(i, _)| i).collect::<Vec<_>>();
            splits.reverse();
            for pos in splits {
                let (setting_name, input_name) = (&key[..pos], &key[pos + 1..]);
                if input_name.is_empty() {
                    continue;
                }
                if hokusai::BrushSetting::from_cname(setting_name).is_none() {
                    continue;
                }
                let has_input = data
                    .get("settings")
                    .and_then(|v| v.get(setting_name))
                    .and_then(|v| v.get("inputs"))
                    .and_then(Value::as_object)
                    .map(|o| o.contains_key(input_name))
                    .unwrap_or(false);
                if !has_input {
                    continue;
                }
                let mut points: Vec<Value> = Vec::new();
                let mut ok = true;
                for pair in knots.as_array().map(|v| v.as_slice()).unwrap_or(&[]) {
                    let Some(pair) = pair.as_array() else {
                        ok = false;
                        break;
                    };
                    let (Some(at), Some(factor)) = (
                        pair.first().and_then(Value::as_f64),
                        pair.get(1).and_then(Value::as_f64),
                    ) else {
                        ok = false;
                        break;
                    };
                    if factor <= 0.0 {
                        ok = false;
                        break;
                    }
                    points.push(json!([at, factor.ln()]));
                }
                if !ok || points.is_empty() {
                    continue;
                }
                if let Some(inputs) = data
                    .get_mut("settings")
                    .and_then(Value::as_object_mut)
                    .and_then(|m| m.get_mut(setting_name))
                    .and_then(|v| v.get_mut("inputs"))
                    .and_then(Value::as_object_mut)
                {
                    inputs.insert(input_name.to_string(), json!({ "points": points }));
                    applied
                        .push(json!({"curve": key, "setting": setting_name, "input": input_name}));
                }
                break;
            }
        }
    }
    if applied.is_empty() {
        return Err(err_detail!(InvalidArgument, "curve 里没有可识别的键 ⇒ 两种写法：① 七个语义键 size_pressure ／ opacity_pressure ／ tilt_size ／ size_speed ／ opacity_speed ／ opacity_multiply_pressure ／ smudge_stroke ✓；② **任意 `{设置}_{输入}`**（例 `radius_logarithmic_speed1`、`hardness_pressure`）✓ —— 设置名取自 MyPaint 动力学规范名（见 `docs/design/brush-params.md`），输入名沿用该笔 `inputs` 里的键 ✓" .to_string()));
    }
    let imported = persist_brush_json(ctx, &name, &data)?;
    Ok(json!({
        "ok": true,
        "brush": name,
        "applied": applied,
        "imported": imported,
        "note": "倍率已按 ln(倍率) 写进对数域偏移 ✓；改的是工作区缓存里的同名笔刷（预设覆盖内置 ✓）",
    }))
}

/// **`list_engine_capabilities`** ✓：一处导出引擎的**全部能力面** ✓。
fn read_list_engine_capabilities(_ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let brush_settings: Vec<&str> = hokusai::BrushSetting::ALL
        .iter()
        .map(|setting| setting.cname())
        .collect();
    Ok(json!({
        "ok": true,
        "blend_modes": yanshi_render::blend::BlendMode::NAMES,
        "filters": yanshi_render::FILTER_NAMES,
        "adjustments": yanshi_render::ADJUSTMENT_NAMES,
        "retouch_kinds": yanshi_render::object::RETOUCH_KINDS,
        "liquify_kinds": yanshi_render::object::LIQUIFY_KINDS,
        "mediums": ["oil", "watercolor", "marker", "pencil", "pixel"],
        "example_mediums": ["example"],
        "dab_shape": {
            "supported": ["circle", "ellipse"],
            "verified_settings": ["elliptical_dab_ratio", "elliptical_dab_angle"],
            "unverified_settings": [],
            "note": "椭圆 dab 与角度都生效（外部复测实测：ratio=1 与 8 的像素不同、angle=0 与 90 得到\n                     明显不同的扁平笔触）。我此前把这两项列为 ignored 是错的——那只是'我没验证过'，\n                     不是'引擎不支持'。其余组合未逐一验证，标 unverified 而非 ignored。",
        },
        "retouch_kind_tools": {
            "clone_stamp": "clone_stamp",
            "heal": "heal_stamp",
            "smudge": "smudge",
            "erase": "erase",
        },
        "brush_aliases": BRUSH_ALIASES,
        "filters_needing_params": {
            "dehaze": ["air"],
        },
        "medium_params": {
            "names": ["color", "color_mixing", "color_space", "color_to", "layer_id", "load", "medium", "object_id", "points", "size", "smooth", "symmetry", "texture", "wetness"],
            "load": "0..1（缺省 1；越画越少）",
            "wetness": "0..1（缺省 0.4）",
            "color_mixing": ["rgb", "linear", "pigment"],
            "color_space": ["srgb", "linear"],
        },
        "brush_settings": brush_settings,
        "counts": {
            "blend_modes": yanshi_render::blend::BlendMode::NAMES.len(),
            "filters": yanshi_render::FILTER_NAMES.len(),
            "adjustments": yanshi_render::ADJUSTMENT_NAMES.len(),
            "retouch_kinds": yanshi_render::object::RETOUCH_KINDS.len(),
            "liquify_kinds": yanshi_render::object::LIQUIFY_KINDS.len(),
            "brush_settings": hokusai::BrushSetting::ALL.len(),
        },
        "note": "每个列表都引用引擎常量 ✓；加一种只改一处 ✓；example-dab 是示例介质，不是给成品用的 ✗",
    }))
}

/// **`get_brush_settings`** ✓：把引擎真正实现的全部动力学读出来 ✓。
fn read_get_brush_settings(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let brush_name = require_str(args, "brush")?;
    let (name, _brush) = load_brush(ctx.workspace, &brush_name)?;
    let source = ctx.workspace.resolve_asset("brush", &name)?;
    let text = std::fs::read_to_string(&source).map_err(|error| {
        err_detail!(ReferenceNotFound, format!("读不到笔刷 {}：{error}", source.display()))
    })?;
    let parsed = hokusai::myb::from_str(&text).map_err(|error| {
        err_detail!(InvalidArgument, format!("{name} 不是合法的 .myb：{error}"))
    })?;
    let raw: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({}));
    let mut settings = serde_json::Map::new();
    let mut known: Vec<&str> = Vec::new();
    for setting in hokusai::BrushSetting::ALL {
        let cname = setting.cname();
        known.push(cname);
        settings.insert(
            cname.to_owned(),
            json!({"base_value": parsed.get(*setting).base_value}),
        );
    }
    let mut unknown: Vec<Value> = Vec::new();
    if let Some(map) = raw.get("settings").and_then(Value::as_object) {
        for key in map.keys() {
            if !known.contains(&key.as_str()) {
                unknown.push(json!(key));
            }
        }
    }
    Ok(json!({
        "ok": true,
        "brush": name,
        "count": settings.len(),
        "settings": settings,
        "unknown": unknown,
        "note": "全部规范名即引擎（hokusai）实现的 MyPaint 动力学 ✓；unknown 是引擎不认识、会被忽略的键 ✓",
    }))
}

/// **`set_brush_setting`** ✓：写一项 `base_value`（**不动 `inputs` 曲线** ✗）。
fn write_set_brush_setting(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let brush_name = require_str(args, "brush")?;
    let setting = require_str(args, "setting")?;
    let value = args.get("value").and_then(Value::as_f64).ok_or_else(|| {
        err_detail!(InvalidArgument, "value 必须是数字".to_string())
    })?;
    let canonical = hokusai::BrushSetting::from_cname(&setting).ok_or_else(|| {
        err_detail!(InvalidArgument, format!("未知笔刷设置 {setting} ⇒ 用 get_brush_settings 看可用名字（共 {} 项）", hokusai::BrushSetting::ALL.len()))
    })?;
    let (name, _brush) = load_brush(ctx.workspace, &brush_name)?;
    let source = ctx.workspace.resolve_asset("brush", &name)?;
    let text = std::fs::read_to_string(&source).map_err(|error| {
        err_detail!(ReferenceNotFound, format!("读不到笔刷 {}：{error}", source.display()))
    })?;
    let mut data: Value = serde_json::from_str(&text).map_err(|error| {
        err_detail!(InvalidArgument, format!("{name} 不是合法的 .myb JSON：{error}"))
    })?;
    let Some(settings) = data.get_mut("settings").and_then(Value::as_object_mut) else {
        return Err(err_detail!(InvalidArgument, "这份 .myb 里没有 settings 对象".to_string()));
    };
    let entry = settings
        .entry(canonical.cname().to_string())
        .or_insert_with(|| json!({"base_value": 0.0, "inputs": {}}));
    let Some(slot) = entry.get_mut("base_value") else {
        return Err(err_detail!(InvalidArgument, format!("settings.{} 里没有 base_value", canonical.cname())));
    };
    *slot = json!(value);
    let imported = persist_brush_json(ctx, &name, &data)?;
    Ok(json!({
        "ok": true,
        "brush": name,
        "setting": canonical.cname(),
        "value": value,
        "imported": imported,
        "note": "只改了 base_value ✓；inputs 动力学曲线未动 ✓（那归 set_brush_dynamics）",
    }))
}

fn write_set_layer_blend(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let mode = require_str(args, "mode")?;
    const ALLOWED: [&str; yanshi_render::blend::BlendMode::NAMES.len()] =
        yanshi_render::blend::BlendMode::NAMES;
    let lowered = mode.to_ascii_lowercase();
    if !ALLOWED.contains(&lowered.as_str()) {
        return Err(err_detail!(InvalidArgument, format!("未知混合模式 {mode} ⇒ 可用：{}", ALLOWED.join(" / "))));
    }
    let applied = write_set_property(
        ctx,
        &json!({"layer_id": layer_id, "key": "blend_mode", "value": lowered}),
    )?;
    Ok(json!({
        "ok": true,
        "layer_id": layer_id,
        "mode": lowered,
        "applied": applied,
        "hint": "normal 是缺省 ✓ ⇒ 不设它就是老行为（逐字节不变）✓",
    }))
}

fn write_set_property(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let key = require_str(args, "key")?;
    let value = args.get("value").cloned().unwrap_or(Value::Null);
    let object_id = optional_str(args, "object_id");
    let layer_id = optional_str(args, "layer_id");
    let is_layer = layer_id.is_some();
    if object_id.is_none() && layer_id.is_none() {
        return Err(err_detail!(InvalidArgument, "set_property 需要 object_id 或 layer_id"));
    }
    let mut payload = json!({"key": key, "value": value});
    if let Some(object_id) = object_id {
        payload["object_id"] = json!(object_id);
    }
    if let Some(layer_id) = layer_id {
        payload["layer_id"] = json!(layer_id);
    }
    let result = ctx.commit(AtomKind::SetProperty, payload)?;
    let region = region_of(&result);
    let mut value = finish_mutation(ctx, &result, region)?;
    if is_layer && key == "background" {
        let note = "图层 set_property 的 background 未生效：图层没有 background 字段，\
            该值只存进图层 metadata，文档底色与渲染像素均未变；改底色目前没有合法入口，\
            不要以本次 ok:true 判断底色已改";
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.push(json!(note)),
            _ => value["warnings"] = json!([note]),
        }
    }
    Ok(value)
}

fn write_lock_layer(ctx: &mut ToolContext<'_>, args: &Value, locked: bool) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"layer_id": layer_id, "key": "locked", "value": locked}),
    )?;
    finish_mutation(ctx, &result, None)
}

/// 调整 / 滤镜（都通过 `CreateObject` 创建，由内核的 `parse_object` 统一解释）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EffectKind {
    /// 调整对象（`data.adjustment_type`）。
    Adjustment,
    /// 滤镜对象（`data.filter_name`）。
    Filter,
}

impl EffectKind {
    /// 对象类型名（5.1 `type` 字段）。
    const fn object_type(self) -> &'static str {
        match self {
            Self::Adjustment => "adjustment",
            Self::Filter => "filter",
        }
    }

    /// 内核支持的名字（单一来源：`yanshi_render`）。
    fn supported(self) -> &'static [&'static str] {
        match self {
            Self::Adjustment => &yanshi_render::ADJUSTMENT_NAMES,
            Self::Filter => &yanshi_render::FILTER_NAMES,
        }
    }

    /// 参数键名（`adjustment_type` / `filter_name`）。
    const fn key(self) -> &'static str {
        match self {
            Self::Adjustment => "adjustment_type",
            Self::Filter => "filter_name",
        }
    }
}

/// 校验效果参数：内核没实现的类型/越界数值一律在工具层拒绝（5.7），不写入日志。
fn parse_cube_lut(text: &str) -> Result<(u32, Vec<f32>)> {
    let err =
        |detail: String| err_detail!(InvalidArgument, detail);
    let mut size: Option<u32> = None;
    let mut domain_min: Option<[f32; 3]> = None;
    let mut domain_max: Option<[f32; 3]> = None;
    let mut table: Vec<f32> = Vec::new();
    for (line_number, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        let keyword = words.next().unwrap_or_default();
        match keyword {
            "TITLE" => {}
            "LUT_3D_SIZE" => {
                let count: u32 = words
                    .next()
                    .and_then(|word| word.parse().ok())
                    .ok_or_else(|| err(format!("第 {line_number} 行 LUT_3D_SIZE 后面不是数字")))?;
                if size.replace(count).is_some() {
                    return Err(err("出现两次 LUT_3D_SIZE".to_owned()));
                }
            }
            "LUT_1D_SIZE" | "LUT_1D_INPUT_RANGE" => {
                return Err(err("只支持 3D LUT（.cube 里的 1D 部分不支持）".to_owned()));
            }
            "DOMAIN_MIN" | "DOMAIN_MAX" => {
                let triple: Option<[f32; 3]> = (|| {
                    let mut values = [0.0f32; 3];
                    for slot in values.iter_mut() {
                        *slot = words.next()?.parse().ok()?;
                    }
                    Some(values)
                })();
                let triple = triple.ok_or_else(|| {
                    err(format!("第 {line_number} 行 {keyword} 后面不是三个数字"))
                })?;
                if keyword == "DOMAIN_MIN" {
                    domain_min = Some(triple);
                } else {
                    domain_max = Some(triple);
                }
            }
            _ => {
                let Some(size) = size else {
                    return Err(err(format!(
                        "第 {line_number} 行数据出现在 LUT_3D_SIZE 之前"
                    )));
                };
                let triple: Option<[f32; 3]> = (|| {
                    let mut values = [0.0f32; 3];
                    values[0] = keyword.parse().ok()?;
                    for slot in values.iter_mut().skip(1) {
                        *slot = words.next()?.parse().ok()?;
                    }
                    if words.next().is_some() {
                        return None;
                    }
                    Some(values)
                })();
                let triple = triple
                    .ok_or_else(|| err(format!("第 {line_number} 行不是 `r g b` 三个数字")))?;
                for value in triple {
                    if !(0.0..=1.0).contains(&value) {
                        return Err(err(format!(
                            "第 {line_number} 行 LUT 值必须在 [0,1] 内，得到 {value}"
                        )));
                    }
                }
                if table.len() >= size as usize * size as usize * size as usize * 3 {
                    return Err(err("数据行数超过 LUT_3D_SIZE³".to_owned()));
                }
                table.extend_from_slice(&triple);
            }
        }
    }
    let Some(size) = size else {
        return Err(err("缺少 LUT_3D_SIZE".to_owned()));
    };
    let expected = size as usize * size as usize * size as usize * 3;
    if table.len() != expected {
        return Err(err(format!(
            "数据行数 {} 与 LUT_3D_SIZE³={} 不符（缺 {} 个分量）",
            table.len() / 3,
            size as usize * size as usize * size as usize,
            expected - table.len()
        )));
    }
    if let Some(min) = domain_min {
        if min != [0.0, 0.0, 0.0] {
            return Err(err(format!("DOMAIN_MIN 必须为 0 0 0，得到 {min:?}")));
        }
    }
    if let Some(max) = domain_max {
        if max != [1.0, 1.0, 1.0] {
            return Err(err(format!("DOMAIN_MAX 必须为 1 1 1，得到 {max:?}")));
        }
    }
    Ok((size, table))
}

/// `color_lut` 的 `path` 参数处理：在 `add/update_adjustment` 写入文档前，
fn resolve_lut_path(
    name: &str,
    params: &mut serde_json::Map<String, Value>,
    root: Option<&std::path::Path>,
) -> Result<()> {
    if name != "color_lut" {
        return Ok(());
    }
    let Some(path) = params
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return Ok(());
    };
    if let Some(scheme) = crate::file_source::url_scheme(&path) {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!(
                "path 的 scheme 不支持：{scheme}://（本地文件请直接给路径，不要用 file://）"
            )),
        ));
    }
    let (bytes, _resolved) = crate::file_source::resolve_local_path(
        &path,
        root,
        crate::file_source::max_upload_bytes(),
    )?;
    let text = String::from_utf8(bytes).map_err(|_| {
        err_detail!(InvalidArgument, format!("color_lut 的 path 不是 UTF-8 文本：{path}"))
    })?;
    let (size, table) = parse_cube_lut(&text)?;
    if size > 64 {
        return Err(err_detail!(InvalidArgument, format!("color_lut 的 LUT_3D_SIZE 不能超过 64，得到 {size}")));
    }
    params.insert("size".to_owned(), json!(size));
    params.insert(
        "table".to_owned(),
        Value::Array(table.iter().map(|value| json!(value)).collect()),
    );
    Ok(())
}

/// **impasto/relief 的 alpha 恒定警告探针**（报告 5+6 §2 第 2 项）。
fn relief_alpha_constant_detail(ctx: &mut ToolContext<'_>, object_id: &str) -> Option<String> {
    let state = document_state(ctx).ok()?;
    let object = state.objects.get(object_id)?;
    if object.object_type != ObjectType::Filter {
        return None;
    }
    let name = object
        .data
        .get("filter_name")
        .and_then(Value::as_str)?
        .to_owned();
    if !matches!(name.as_str(), "relief" | "emboss" | "impasto") {
        return None;
    }
    let params = object
        .data
        .get("params")
        .cloned()
        .unwrap_or_else(|| json!({}));
    match params.get("height_source").and_then(Value::as_str) {
        None | Some("alpha") => {}
        _ => return None,
    }
    let opacity = object
        .data
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    if opacity <= 0.0 {
        return None;
    }
    let strength = params
        .get("strength")
        .and_then(Value::as_f64)
        .unwrap_or(0.6);
    if strength <= 0.0 {
        return None;
    }
    let layer_id = object.layer_id.clone();
    let filter_key = (object.z_index, object.seq, object.id.clone());
    let mut keep = std::collections::BTreeSet::new();
    for before in state.objects_in_layer(&layer_id) {
        let key = (before.z_index, before.seq, before.id.clone());
        if key < filter_key {
            keep.insert(before.id.clone());
        }
    }
    let bbox = Bbox::new(0.0, 0.0, state.width as f64, state.height as f64);
    let document = ctx.workspace.document_mut(&ctx.doc_id).ok()?;
    let alpha = document
        .below_objects_alpha_constant(bbox, &layer_id, &keep)
        .ok()??;
    let source_note = if params.get("height_source").is_some() {
        "height_source=alpha（显式）"
    } else {
        "height_source 缺省（=alpha）"
    };
    Some(format!(
        "{name}（{source_note}）当前下方内容的 alpha 恒为 {alpha:.3}：高度取 alpha 时高度场无梯度，relief 不产生任何效果；改用 height_source=luminance（高度取 RGB 亮度）即可在全不透明层上见效"
    ))
}

/// 把一条警告对象追加到回执顶层 `warnings`（已是数组则续接，不是数组则重建）。
fn push_top_warning(response: &mut Value, result: &CommitResult, kind: &str, detail: String) {
    let warning = json!({
        "atom_id": result.atom_id,
        "seq": result.seq,
        "kind": kind,
        "detail": detail,
    });
    match response.get_mut("warnings").and_then(Value::as_array_mut) {
        Some(list) => list.push(warning),
        None => response["warnings"] = json!([warning]),
    }
}

fn write_add_effect(ctx: &mut ToolContext<'_>, args: &Value, kind: EffectKind) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let name = require_str(args, kind.key())?;
    let mut params = args.get("params").cloned().unwrap_or_else(|| json!({}));
    if let Value::Object(map) = &mut params {
        resolve_lut_path(&name, map, ctx.workspace.root_path())?;
        map.remove("path");
    }
    validate_effect(kind, &name, &params)?;
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    if ensure_object_slot(ctx, &object_id)? == ObjectSlot::Tombstoned {
        return revive_effect_in_place(
            ctx,
            kind,
            ReviveEffect {
                layer_id: &layer_id,
                object_id: &object_id,
                name: &name,
                params,
                opacity,
                label: optional_str(args, "name"),
            },
        );
    }
    let mut data = json!({
        kind.key(): name,
        "params": params,
        "opacity": opacity,
    });
    if let Some(label) = optional_str(args, "name") {
        data["name"] = json!(label);
    }
    if let Some(marker) = args.get("raw_default_wb").and_then(Value::as_object) {
        data["raw_default_wb"] = Value::Object(marker.clone());
    }
    let z_index = match args.get("z_index").and_then(Value::as_i64) {
        Some(z_index) => z_index,
        None => {
            let state = document_state(ctx)?;
            state
                .alive_objects()
                .iter()
                .filter(|object| object.layer_id == layer_id)
                .map(|object| object.z_index)
                .max()
                .map(|max| max + 1)
                .unwrap_or(0)
        }
    };
    let result = ctx.commit(
        AtomKind::CreateObject,
        json!({
            "object_id": object_id.clone(),
            "layer_id": layer_id,
            "type": kind.object_type(),
            "z_index": z_index,
            "data": data,
        }),
    )?;
    let region = region_of(&result);
    let mut response = finish_mutation(ctx, &result, region)?;
    if kind == EffectKind::Filter {
        if let Some(detail) = relief_alpha_constant_detail(ctx, &object_id) {
            push_top_warning(
                &mut response,
                &result,
                "relief_no_effect_constant_alpha",
                detail,
            );
        }
    }
    Ok(response)
}

/// **复活并替换**（期 1 E-b）：`write_add_effect` 的墓碑支路。
struct ReviveEffect<'a> {
    /// 调用方指定的目标图层（须与墓碑旧身所属图层一致）。
    layer_id: &'a str,
    /// 撞上墓碑的确定性对象 id。
    object_id: &'a str,
    /// 本次要落的效果名（须与墓碑旧身的效果名一致）。
    name: &'a str,
    /// 完整新参数（整组替换旧参数）。
    params: Value,
    /// 不透明度。
    opacity: f64,
    /// 对象显示名（给了才覆盖）。
    label: Option<String>,
}

fn revive_effect_in_place(
    ctx: &mut ToolContext<'_>,
    kind: EffectKind,
    revive: ReviveEffect<'_>,
) -> Result<Value> {
    let ReviveEffect {
        layer_id,
        object_id,
        name,
        params,
        opacity,
        label,
    } = revive;
    let state = document_state(ctx)?;
    let existing = state
        .objects
        .get(object_id)
        .expect("墓碑支路已由 ensure_object_slot 确认对象在状态里");
    let want_type = match kind {
        EffectKind::Adjustment => ObjectType::Adjustment,
        EffectKind::Filter => ObjectType::Filter,
    };
    if existing.object_type != want_type {
        return Err(err_detail!(InvalidArgument, format!("对象 {object_id} 已被删除且不是{}对象（实际 {:?}），拒绝以复活名义改型；请先 restore_object 恢复或换 object_id", kind.object_type(), existing.object_type))
        .with_object(object_id.to_owned()));
    }
    let existing_name = existing
        .data
        .get(kind.key())
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if existing_name != name {
        return Err(err_detail!(InvalidArgument, format!("对象 {object_id} 已被删除且效果是「{existing_name}」，与本次要落的「{name}」不一致，拒绝复活改名；请先 restore_object 恢复或换 object_id"))
        .with_object(object_id.to_owned()));
    }
    if existing.layer_id != layer_id {
        if state.layer_alive(&existing.layer_id) {
            return Err(err_detail!(InvalidArgument, format!("对象 {object_id} 已被删除且属于图层 {}（它还在），与本次目标图层 {layer_id} 不一致，复活不跨层；请先 restore_object 恢复后移层，或换 object_id", existing.layer_id))
            .with_object(object_id.to_owned()));
        }
    }
    let orphan: Option<(String, String)> =
        if existing.layer_id != layer_id && !state.layer_alive(&existing.layer_id) {
            state
                .layers
                .get(existing.layer_id.as_str())
                .and_then(|layer| layer.deleted_by.clone())
                .map(|atom| (existing.layer_id.clone(), atom.to_string()))
        } else {
            None
        };
    let opened_here = ctx.changeset.is_none()
        && ctx
            .workspace
            .open_changeset(&ctx.doc_id, &ctx.session)
            .is_none();
    let previous = if opened_here {
        ctx.changeset.replace(yanshi_core::Changeset::new_id())
    } else {
        None
    };
    let outcome = (|| {
        if let Some((_, cascade_atom)) = &orphan {
            ctx.commit(AtomKind::Revert, json!({ "target": cascade_atom }))
                .map_err(|error| {
                    YanshiError::new(
                        error.code,
                        ErrorContext::detail(format!(
                            "对象 {object_id} 的删除来自图层 {} 的级联墓碑 ✗ 而那次级联撤不开 ✗：{}",
                            existing.layer_id, error.context.detail.clone().unwrap_or_default()
                        )),
                    )
                    .with_object(object_id.to_owned())
                })?;
        }
        revive_object(ctx, object_id)?;
        let state = document_state(ctx)?;
        let object = state.objects.get(object_id).expect("复活后对象必在状态里");
        let mut data = object.data.clone();
        data["params"] = params;
        data["opacity"] = json!(opacity);
        if let Some(label) = &label {
            data["name"] = json!(label);
        }
        let owner_layer = if orphan.is_some() {
            layer_id.to_owned()
        } else {
            object.layer_id.clone()
        };
        let result = ctx.commit(
            AtomKind::Supersede,
            json!({"object_id": object_id, "layer_id": owner_layer, "data": data}),
        )?;
        if let Some((dead_layer, _)) = &orphan {
            ctx.commit(AtomKind::Tombstone, json!({ "layer_id": dead_layer }))?;
        }
        let region = region_of(&result);
        let mut value = finish_mutation(ctx, &result, region)?;
        if kind == EffectKind::Filter {
            if let Some(detail) = relief_alpha_constant_detail(ctx, object_id) {
                push_top_warning(
                    &mut value,
                    &result,
                    "relief_no_effect_constant_alpha",
                    detail,
                );
            }
        }
        value["revived"] = json!(true);
        Ok(value)
    })();
    if opened_here {
        ctx.changeset = previous;
    }
    outcome
}

/// **批量配方 `apply_adjustments`**（包 B，2026-10-21）：一次调用按序建多个调整对象。
fn write_apply_adjustments(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let items = require_array(args, "adjustments")?;
    if items.is_empty() {
        return Err(err_detail!(InvalidArgument, "adjustments 不能为空"));
    }
    if items.len() > 32 {
        return Err(err_detail!(InvalidArgument, format!("一次最多 32 项调整（收到 {}）", items.len())));
    }
    let default_layer = optional_str(args, "layer_id");
    let state = document_state(ctx)?;
    struct PreparedAdjustment {
        layer_id: String,
        name: String,
        params: Value,
        opacity: f64,
        object_id: String,
        label: Option<String>,
        z_index: Option<i64>,
    }
    let mut prepared: Vec<PreparedAdjustment> = Vec::with_capacity(items.len());
    let mut seen_ids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let wrap = |error: YanshiError| {
            let detail = error
                .context
                .detail
                .clone()
                .unwrap_or_else(|| format!("{:?}", error.code));
            YanshiError::new(
                error.code,
                ErrorContext::detail(format!(
                    "adjustments[{index}]（第 {} 项）非法：{detail}",
                    index + 1
                )),
            )
        };
        let Some(item_object) = item.as_object() else {
            return Err(err_detail!(InvalidArgument, format!("adjustments[{index}]（第 {} 项）必须是对象 {{adjustment_type, params, layer_id?}}", index + 1)));
        };
        let item_args = Value::Object(item_object.clone());
        let layer_id = optional_str(&item_args, "layer_id")
            .or_else(|| default_layer.clone())
            .ok_or_else(|| {
                wrap(err_detail!(InvalidArgument, "缺少 layer_id（项内与顶层都没给）"))
            })?;
        if !state.layers.contains_key(&layer_id) {
            return Err(wrap(
                err_detail!(ReferenceNotFound, format!("图层 {layer_id} 不存在"))
                .with_layer(layer_id.clone()),
            ));
        }
        let name = require_str(&item_args, "adjustment_type").map_err(wrap)?;
        let mut params = item.get("params").cloned().unwrap_or_else(|| json!({}));
        if let Value::Object(map) = &mut params {
            resolve_lut_path(&name, map, ctx.workspace.root_path()).map_err(wrap)?;
            map.remove("path");
        }
        validate_effect(EffectKind::Adjustment, &name, &params).map_err(wrap)?;
        let object_id = optional_str(&item_args, "object_id")
            .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
        if !seen_ids.insert(object_id.clone()) {
            return Err(wrap(err_detail!(InvalidArgument, format!("object_id {object_id} 在配方内重复"))));
        }
        match object_slot(&state, &object_id) {
            ObjectSlot::Alive => {
                return Err(wrap(err_detail!(InvalidArgument, format!("object_id {object_id} 已存在"))));
            }
            ObjectSlot::Tombstoned => {
                return Err(wrap(err_detail!(InvalidArgument, format!("object_id {object_id} 已被删除（墓碑）；批量配方只收新 id——先用 restore_object 恢复，或用 add_adjustment 以同 id 复活并换新参数"))));
            }
            ObjectSlot::Absent => {}
        }
        prepared.push(PreparedAdjustment {
            layer_id,
            name,
            params,
            opacity: item
                .get("opacity")
                .and_then(Value::as_f64)
                .unwrap_or(1.0)
                .clamp(0.0, 1.0),
            object_id,
            label: optional_str(&item_args, "name"),
            z_index: item.get("z_index").and_then(Value::as_i64),
        });
    }
    let mut next_z: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    for object in state.alive_objects() {
        let entry = next_z.entry(object.layer_id.clone()).or_insert(i64::MIN);
        *entry = (*entry).max(object.z_index);
    }
    let mut object_ids: Vec<String> = Vec::with_capacity(prepared.len());
    let mut last_result = None;
    for item in &prepared {
        let z_index = match item.z_index {
            Some(z_index) => z_index,
            None => {
                let entry = next_z.entry(item.layer_id.clone()).or_insert(0);
                *entry += 1;
                *entry
            }
        };
        let mut data = json!({
            "adjustment_type": item.name,
            "params": item.params,
            "opacity": item.opacity,
        });
        if let Some(label) = &item.label {
            data["name"] = json!(label);
        }
        let committed = object_ids.len();
        let atom_id = item.object_id.clone();
        let result = ctx.commit(
            AtomKind::CreateObject,
            json!({
                "object_id": item.object_id,
                "layer_id": item.layer_id,
                "type": "adjustment",
                "z_index": z_index,
                "data": data,
            }),
        )
        .map_err(|mut error| {
            if committed == 0 {
                return error;
            }
            error.context = Box::new(yanshi_core::ErrorContext {
                detail: Some(format!(
                    "已提交 {committed} 项后，第 {} 项（{atom_id}）失败 ⇒ **前面的项已经落库**（日志逐条 append，没有多原子事务）",
                    committed + 1
                )),
                ..*error.context
            });
            error
        })?;
        object_ids.push(item.object_id.clone());
        last_result = Some(result);
    }
    let last = last_result.expect("已校验非空，必有至少一项");
    let region = region_of(&last);
    let mut value = finish_mutation(ctx, &last, region)?;
    value["created"] = json!(object_ids.len());
    value["object_ids"] = json!(object_ids);
    value["adjustments_applied"] = json!(prepared
        .iter()
        .map(|item| item.name.clone())
        .collect::<Vec<_>>());
    Ok(value)
}

fn write_update_effect(ctx: &mut ToolContext<'_>, args: &Value, kind: EffectKind) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let patch = require_object(args, "params")?.clone();
    let state = document_state(ctx)?;
    let object = state.objects.get(&object_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在"))
        .with_object(object_id.clone())
    })?;
    if object.object_type
        != match kind {
            EffectKind::Adjustment => ObjectType::Adjustment,
            EffectKind::Filter => ObjectType::Filter,
        }
    {
        let pointer = match object.object_type {
            ObjectType::Filter => "请用 update_filter",
            ObjectType::Adjustment => "请用 update_adjustment",
            _ => "请用 update_filter / update_adjustment",
        };
        return Err(err_detail!(InvalidArgument, format!("{object_id} 不是{}对象（它是{}对象）；{pointer}", kind.object_type(), object_type_name(object.object_type))));
    }
    let existing_name = object
        .data
        .get(kind.key())
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut merged = object
        .data
        .get("params")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let (Value::Object(target), Value::Object(patch)) = (&mut merged, &patch) {
        for (key, value) in patch {
            target.insert(key.clone(), value.clone());
        }
    } else {
        merged = patch.clone();
    }
    if let Value::Object(map) = &mut merged {
        resolve_lut_path(&existing_name, map, ctx.workspace.root_path())?;
        map.remove("path");
    }
    validate_effect(kind, &existing_name, &merged)?;
    let mut data = object.data.clone();
    data["params"] = merged;
    if let Some(opacity) = args.get("opacity").and_then(Value::as_f64) {
        data["opacity"] = json!(opacity.clamp(0.0, 1.0));
    }
    let layer_id = object.layer_id.clone();
    let result = ctx.commit(
        AtomKind::Supersede,
        json!({"object_id": object_id.clone(), "layer_id": layer_id, "data": data}),
    )?;
    let region = region_of(&result);
    let mut response = finish_mutation(ctx, &result, region)?;
    if kind == EffectKind::Filter {
        if let Some(detail) = relief_alpha_constant_detail(ctx, &object_id) {
            push_top_warning(
                &mut response,
                &result,
                "relief_no_effect_constant_alpha",
                detail,
            );
        }
    }
    Ok(response)
}

/// 从**落盘 JSON** 估一个包围盒（`rect`/`ellipse` 用 x/y/w/h，`polygon` 取点集极值）。
fn shape_json_bbox(shape: &Value) -> Option<(f64, f64, f64, f64)> {
    match shape.get("kind").and_then(Value::as_str).unwrap_or("") {
        "rect" | "ellipse" => {
            let n = |k: &str| shape.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            let (x, y, w, h) = (n("x"), n("y"), n("w"), n("h"));
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            Some((x, y, x + w, y + h))
        }
        "polygon" => {
            let pts = shape.get("points").and_then(Value::as_array)?;
            let mut bb = (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            );
            for p in pts {
                let Some(a) = p.as_array() else { continue };
                let x = a.first().and_then(Value::as_f64)?;
                let y = a.get(1).and_then(Value::as_f64)?;
                bb = (bb.0.min(x), bb.1.min(y), bb.2.max(x), bb.3.max(y));
            }
            (bb.2 > bb.0 && bb.3 > bb.1).then_some(bb)
        }
        "path" => {
            let parsed = yanshi_render::object::parse_path_subpaths(shape).ok()?;
            let (x, y, w, h) = yanshi_render::object::path_control_bbox(&parsed.subpaths)?;
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            Some((x, y, x + w, y + h))
        }
        "bitmap" => bitmap_bbox(shape),
        _ => bitmap_bbox(shape),
    }
}

/// **位图选区的 bbox**：`bbox` 是**数组** `[x, y, w, h]`（`commit_bitmap_selection` 与折叠层都用这个）
fn bitmap_bbox(shape: &Value) -> Option<(f64, f64, f64, f64)> {
    let a = shape.get("bbox").and_then(Value::as_array)?;
    let n = |i: usize| a.get(i).and_then(Value::as_f64);
    let (x, y, w, h) = (n(0)?, n(1)?, n(2)?, n(3)?);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    Some((x, y, x + w, y + h))
}

/// 把两个选区形状按 `mode` 合成为一张位图：写 blob、注册掩膜、返回 `(bbox, blob_hash, png_len)`。
pub(super) fn merge_selection_shapes(
    ctx: &mut ToolContext<'_>,
    old_json: &Value,
    new_json: &Value,
    mode: &str,
) -> Result<Option<([i32; 4], String, usize)>> {
    let old = yanshi_render::selection::SelectionShape::from_value(old_json);
    let new = yanshi_render::selection::SelectionShape::from_value(new_json);
    let (Some(ob), Some(nb)) = (shape_json_bbox(old_json), shape_json_bbox(new_json)) else {
        return Ok(None);
    };
    let x0 = ob.0.min(nb.0).floor() as i32;
    let y0 = ob.1.min(nb.1).floor() as i32;
    let x1 = ob.2.max(nb.2).ceil() as i32;
    let y1 = ob.3.max(nb.3).ceil() as i32;
    let (w, h) = ((x1 - x0).max(0) as usize, (y1 - y0).max(0) as usize);
    if w == 0 || h == 0 {
        return Ok(None);
    }
    const MAX_MERGE_PIXELS: usize = 64 * 1024 * 1024; // 8192×8192 = 64 MB
    let pixels = w.saturating_mul(h);
    if pixels > MAX_MERGE_PIXELS {
        return Err(err_detail!(InvalidArgument, format!("选区布尔合并的区域过大（{w}×{h} = {pixels} 像素）⇒ 拒绝；                 上限 {MAX_MERGE_PIXELS} 像素。请让两个选区靠近，或先各自裁到画布内")));
    }
    let mut out = vec![0u8; pixels];
    let mut any = false;
    for y in 0..h {
        for x in 0..w {
            let px = f64::from(x0) + x as f64 + 0.5;
            let py = f64::from(y0) + y as f64 + 0.5;
            let a = f64::from(old.coverage(px, py)).clamp(0.0, 1.0);
            let b = f64::from(new.coverage(px, py)).clamp(0.0, 1.0);
            let v = match mode {
                "add" => a.max(b),
                "subtract" => (a - b).max(0.0),
                "intersect" => a.min(b),
                _ => a,
            };
            let q = (v * 255.0).round() as u8;
            if q > 0 {
                any = true;
            }
            out[y * w + x] = q;
        }
    }
    if !any {
        return Ok(None);
    }
    let png =
        yanshi_render::png::encode_png_l8(w as u32, h as u32, &out).expect("内存 PNG 编码不会失败");
    let png_len = png.len();
    let hash_str = ctx.workspace.store().put(&png)?.to_string();
    yanshi_render::selection::register_bitmap_mask(
        hash_str.clone(),
        std::sync::Arc::new(yanshi_render::selection::DecodedBitmapMask {
            width: w as u32,
            height: h as u32,
            data: out,
        }),
    );
    Ok(Some(([x0, y0, w as i32, h as i32], hash_str, png_len)))
}

fn read_list_selections(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let rows: Vec<_> = {
        let state = document_state(ctx)?;
        state
            .selections
            .values()
            .filter(|selection| !selection.is_deleted())
            .map(|selection| {
                (
                    selection.id.clone(),
                    selection.shape.clone(),
                    selection.feather,
                    selection.mode.clone(),
                    selection.invert,
                    selection.linked_layer.clone(),
                    selection.refined_edges,
                    false,
                )
            })
            .collect()
    };
    let mut selections: Vec<Value> = Vec::with_capacity(rows.len());
    for (id, shape, feather, mode, invert, linked_layer, refined_edges, _) in rows {
        let (area, area_exact) = selection_area_px(ctx, &shape);
        selections.push(json!({
            "selection_id": id,
            "shape": shape,
            "area": area,
            "area_exact": area_exact,
            "feather": feather,
            "mode": mode,
            "invert": invert,
            "linked_layer": linked_layer,
            "refined_edges": refined_edges,
        }));
    }
    Ok(json!({"selections": selections, "count": selections.len()}))
}

/// 修图对象（`clone_stamp` / `heal`）：内核只实现了这两种，其余类型不放行。
fn write_retouch(ctx: &mut ToolContext<'_>, args: &Value, retouch_type: &str) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let points = require_array(args, "points")?;
    if points.is_empty() {
        return Err(err_detail!(InvalidArgument, "修图至少需要一个点"));
    }
    let mut parsed: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    for point in points {
        let pair = point.as_array().ok_or_else(|| {
            err_detail!(InvalidArgument, "修图的 points 必须是 [[x,y], ...]")
        })?;
        let x = pair.first().and_then(Value::as_f64);
        let y = pair.get(1).and_then(Value::as_f64);
        match (x, y) {
            (Some(x), Some(y)) => parsed.push([x, y]),
            _ => {
                return Err(err_detail!(InvalidArgument, "修图的点必须是数字"))
            }
        }
    }
    let size_hint = args.get("size").and_then(Value::as_f64).unwrap_or(24.0);
    let reach_limit = yanshi_render::MAX_EFFECT_PADDING as f64;
    let enforce_reach = |reach: f64, what: &str| -> Result<()> {
        if reach > reach_limit {
            return Err(err_detail!(InvalidArgument, format!("{what} 需要区域外扩 {reach:.0}px，超过内核上限 {reach_limit:.0}px；超出后分块渲染取不到源像素，会导致客户端与服务端结果不一致")));
        }
        Ok(())
    };
    let (dx, dy) = if retouch_type == "smudge" {
        let length = args
            .get("smudge_length")
            .and_then(Value::as_f64)
            .unwrap_or(12.0);
        if !(0.5..=512.0).contains(&length) {
            return Err(err_detail!(InvalidArgument, format!("smudge_length 必须在 [0.5, 512] 内，得到 {length}")));
        }
        enforce_reach(length + size_hint / 2.0 + 2.0, "smudge_length 与 size 组合")?;
        (0.0, 0.0)
    } else {
        let offset = require_array(args, "source_offset")?;
        let dx = offset.first().and_then(Value::as_f64).unwrap_or(0.0);
        let dy = offset.get(1).and_then(Value::as_f64).unwrap_or(0.0);
        if dx == 0.0 && dy == 0.0 {
            return Err(err_detail!(InvalidArgument, "source_offset 不能是 [0,0]（那样只会自我复制）"));
        }
        enforce_reach(
            dx.abs().max(dy.abs()) + size_hint / 2.0 + 2.0,
            "source_offset 与 size 组合",
        )?;
        (dx, dy)
    };
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(24.0);
    {
        let (canvas_w, canvas_h) = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| {
                (
                    document.state().width as f64,
                    document.state().height as f64,
                )
            })
            .unwrap_or((0.0, 0.0));
        if canvas_w > 0.0 && canvas_h > 0.0 && !parsed.is_empty() {
            let half = size * 0.5;
            let (mut ax, mut ay) = (f64::INFINITY, f64::INFINITY);
            let (mut bx, mut by) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            for point in &parsed {
                ax = ax.min(point[0]);
                ay = ay.min(point[1]);
                bx = bx.max(point[0]);
                by = by.max(point[1]);
            }
            let entirely_outside = bx + half <= 0.0
                || by + half <= 0.0
                || ax - half >= canvas_w
                || ay - half >= canvas_h;
            if entirely_outside {
                return Err(err_detail!(InvalidArgument, format!("这次 {retouch_type} 完全在画布**外面** ⇒ 不会有任何像素被揉到 ✓。画布是 {canvas_w}×{canvas_h}（原点在**左上角** ✓），而这条路径的范围是 x {}..{}、y {}..{}（含半径 {half}）", ax - half, bx + half, ay - half, by + half)));
            }
        }
    }
    if !(1.0..=1024.0).contains(&size) {
        return Err(err_detail!(InvalidArgument, format!("size 必须在 [1, 1024] 内，得到 {size}")));
    }
    let hardness = args.get("hardness").and_then(Value::as_f64).unwrap_or(0.6);
    let opacity = args.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
    let deposit = args.get("deposit").and_then(Value::as_f64).unwrap_or(0.0);
    for (key, value) in [("hardness", hardness), ("opacity", opacity)] {
        if !(0.0..=1.0).contains(&value) {
            return Err(err_detail!(InvalidArgument, format!("{key} 必须在 [0, 1] 内，得到 {value}")));
        }
    }
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let z_index = match args.get("z_index").and_then(Value::as_i64) {
        Some(z_index) => z_index,
        None => {
            let state = document_state(ctx)?;
            state
                .alive_objects()
                .iter()
                .filter(|object| object.layer_id == layer_id)
                .map(|object| object.z_index)
                .max()
                .map(|max| max + 1)
                .unwrap_or(0)
        }
    };
    let result = ctx.commit(
        AtomKind::Retouch,
        json!({
            "object_id": object_id,
            "layer_id": layer_id,
            "z_index": z_index,
            "data": {
                "retouch_type": retouch_type,
                "points": parsed,
                "source_offset": [dx, dy],
                "smudge_length": args.get("smudge_length").and_then(Value::as_f64).unwrap_or(12.0),
                "deposit": deposit,
                "size": size,
                "hardness": hardness,
                "opacity": opacity,
            },
        }),
    )?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

/// 图章补丁：抓取源区域像素 → 存 blob（**先于**原子，6.3）→ 建 `raster_patch` 对象。
fn write_patch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let source = parse_bbox(require_object(args, "source_region")?)?;
    if source.w < 1.0 || source.h < 1.0 {
        return Err(err_detail!(InvalidArgument, "source_region 的宽高必须 ≥ 1"));
    }
    let target = require_array(args, "target")?;
    let tx = target.first().and_then(Value::as_f64);
    let ty = target.get(1).and_then(Value::as_f64);
    let (Some(tx), Some(ty)) = (tx, ty) else {
        return Err(err_detail!(InvalidArgument, "target 必须是 [x, y]"));
    };
    let opacity = args.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
    if !(0.0..=1.0).contains(&opacity) {
        return Err(err_detail!(InvalidArgument, format!("opacity 必须在 [0, 1] 内，得到 {opacity}")));
    }
    let (width, height, pixels) = ctx.workspace.render_region_raw(&ctx.doc_id, source)?;
    let blob_hash = ctx.workspace.store().put(&pixels)?;
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let z_index = match args.get("z_index").and_then(Value::as_i64) {
        Some(z_index) => z_index,
        None => {
            let state = document_state(ctx)?;
            state
                .alive_objects()
                .iter()
                .filter(|object| object.layer_id == layer_id)
                .map(|object| object.z_index)
                .max()
                .map(|max| max + 1)
                .unwrap_or(0)
        }
    };
    let result = ctx.commit(
        AtomKind::CreateObject,
        json!({
            "object_id": object_id,
            "layer_id": layer_id,
            "type": "raster_patch",
            "z_index": z_index,
            "data": {
                "bitmap": {
                    "blob_hash": blob_hash.to_string(),
                    "mime_type": yanshi_render::RAW_RGBA_MIME,
                },
                "region": {"x": tx, "y": ty, "w": width, "h": height},
                "width": width,
                "height": height,
                "opacity": opacity,
            },
        }),
    )?;
    let region = region_of(&result).or(Some(Bbox::new(tx, ty, width as f64, height as f64)));
    finish_mutation(ctx, &result, region)
}

/// 估计去雾参数（只读）：整幅渲染后按暗通道先验给出建议大气光。
fn read_estimate_dehaze(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let (width, height) = {
        let state = document_state(ctx)?;
        (state.width, state.height)
    };
    let (raw_width, raw_height, pixels) = ctx.workspace.render_region_raw(
        &ctx.doc_id,
        Bbox::new(0.0, 0.0, width as f64, height as f64),
    )?;
    let (air, dark_mean) = yanshi_render::estimate_atmospheric_light(
        raw_width, raw_height, &pixels,
    )
    .ok_or_else(|| {
        err_detail!(InvalidArgument, "像素数与尺寸不匹配，无法估计")
    })?;
    let suggested_omega = (0.6 + dark_mean * 0.6).clamp(0.6, 0.95);
    Ok(json!({
        "air": air,
        "dark_channel_mean": dark_mean,
        "suggested": {"omega": suggested_omega, "floor": 0.1},
        "note": "把 air/omega/floor 传给 add_filter {filter_name: \"dehaze\"}；渲染逐像素确定性",
    }))
}

/// 液化（`push` / `twirl` / `pinch`）：创建 `liquify` 对象。
fn write_liquify(ctx: &mut ToolContext<'_>, args: &Value, mode: &str) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let points = require_array(args, "points")?;
    if points.is_empty() {
        return Err(err_detail!(InvalidArgument, "liquify 至少需要一个点"));
    }
    let mut parsed: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    for point in &points {
        let pair = point.as_array().ok_or_else(|| {
            err_detail!(InvalidArgument, "liquify 的 points 必须是 [[x,y], ...]")
        })?;
        match (
            pair.first().and_then(Value::as_f64),
            pair.get(1).and_then(Value::as_f64),
        ) {
            (Some(x), Some(y)) => parsed.push([x, y]),
            _ => {
                return Err(err_detail!(InvalidArgument, "liquify 的点必须是数字"))
            }
        }
    }
    let (dx, dy) = if mode == "push" {
        let direction = require_array(args, "direction")?;
        let dx = direction.first().and_then(Value::as_f64).unwrap_or(0.0);
        let dy = direction.get(1).and_then(Value::as_f64).unwrap_or(0.0);
        if dx == 0.0 && dy == 0.0 {
            return Err(err_detail!(InvalidArgument, "direction 不能是 [0,0]"));
        }
        (dx, dy)
    } else {
        (0.0, 0.0)
    };
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(80.0);
    if !(2.0..=2048.0).contains(&size) {
        return Err(err_detail!(InvalidArgument, format!("size 必须在 [2, 2048] 内，得到 {size}")));
    }
    let strength = args.get("strength").and_then(Value::as_f64).unwrap_or(0.5);
    let (low, high) = if mode == "pinch" {
        (-2.0, 2.0)
    } else {
        (0.0, 2.0)
    };
    if !(low..=high).contains(&strength) {
        return Err(err_detail!(InvalidArgument, format!("{mode} 的 strength 必须在 [{low}, {high}] 内，得到 {strength}")));
    }
    let liquify_reach = size / 2.0 + strength * size + 2.0;
    if liquify_reach > yanshi_render::MAX_EFFECT_PADDING as f64 {
        return Err(err_detail!(InvalidArgument, format!("size 与 strength 组合需要区域外扩 {liquify_reach:.0}px，超过内核上限 {}px", yanshi_render::MAX_EFFECT_PADDING)));
    }
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let z_index = match args.get("z_index").and_then(Value::as_i64) {
        Some(z_index) => z_index,
        None => {
            let state = document_state(ctx)?;
            state
                .alive_objects()
                .iter()
                .filter(|object| object.layer_id == layer_id)
                .map(|object| object.z_index)
                .max()
                .map(|max| max + 1)
                .unwrap_or(0)
        }
    };
    let result = ctx.commit(
        AtomKind::Liquify,
        json!({
            "object_id": object_id,
            "layer_id": layer_id,
            "z_index": z_index,
            "data": {
                "liquify_type": mode,
                "points": parsed,
                "size": size,
                "strength": strength,
                "direction": [dx, dy],
            },
        }),
    )?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

fn read_list_effects(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_filter = optional_str(args, "layer_id");
    let state = document_state(ctx)?;
    let effects: Vec<Value> = state
        .alive_objects()
        .into_iter()
        .filter(|object| {
            matches!(
                object.object_type,
                ObjectType::Adjustment | ObjectType::Filter
            )
        })
        .filter(|object| {
            layer_filter
                .as_deref()
                .is_none_or(|id| object.layer_id == id)
        })
        .map(|object| {
            json!({
                "object_id": object.id,
                "layer_id": object.layer_id,
                "type": object.object_type,
                "name": object.data.get("name"),
                "adjustment_type": object.data.get("adjustment_type"),
                "filter_name": object.data.get("filter_name"),
                "params": object.data.get("params"),
                "opacity": object.data.get("opacity"),
                "enabled": object.enabled,
            })
        })
        .collect();
    Ok(json!({
        "effects": effects,
        "count": effects.len(),
        "supported": {
            "adjustments": yanshi_render::ADJUSTMENT_NAMES,
            "filters": yanshi_render::FILTER_NAMES,
        },
        "filter_aliases": [{
            "name": "impasto",
            "alias_of": "relief",
            "note": "同 relief",
        }],
    }))
}

/// 记录一条建议（12.6：`suggest` 原子**包含 patch**）。
fn write_suggest(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let patch = require_array(args, "patch")?;
    if patch.is_empty() {
        return Err(err_detail!(InvalidArgument, "patch 不能为空"));
    }
    if patch.len() > 64 {
        return Err(err_detail!(InvalidArgument, format!("patch 步骤过多（{} > 64）", patch.len())));
    }
    for (index, step) in patch.iter().enumerate() {
        let Some(object) = step.as_object() else {
            return Err(err_detail!(InvalidArgument, format!("patch[{index}] 必须是对象")));
        };
        let Some(tool) = object.get("tool").and_then(Value::as_str) else {
            return Err(err_detail!(InvalidArgument, format!("patch[{index}] 缺少 tool")));
        };
        if tool.trim().is_empty() {
            return Err(err_detail!(InvalidArgument, format!("patch[{index}] 的 tool 为空")));
        }
        if let Some(arguments) = object.get("arguments") {
            if !arguments.is_object() {
                return Err(err_detail!(InvalidArgument, format!("patch[{index}] 的 arguments 必须是对象")));
            }
        }
    }
    let priority = match args.get("priority").and_then(Value::as_i64) {
        None => 5,
        Some(value) if (0..=9).contains(&value) => value,
        Some(value) => {
            return Err(err_detail!(InvalidArgument, format!("priority 必须在 0..9 内，得到 {value}")))
        }
    };
    let annotation_id = optional_str(args, "annotation_id");
    let result = ctx.commit(
        AtomKind::Suggest,
        json!({
            "patch": patch,
            "annotation_id": annotation_id,
            "summary": optional_str(args, "summary"),
            "priority": priority,
        }),
    )?;
    let mut annotation_linked = false;
    if let Some(annotation_id) = annotation_id.as_deref() {
        let now = ctx.now;
        let document = ctx.workspace.document_mut(&ctx.doc_id)?;
        document
            .annotations_mut()
            .link_suggestion(annotation_id, &result.atom_id, now)?;
        annotation_linked = true;
    }
    Ok(json!({
        "suggestion_id": result.atom_id,
        "seq": result.seq,
        "steps": patch.len(),
        "priority": priority,
        "annotation_id": annotation_id,
        "annotation_linked": annotation_linked,
    }))
}

/// 所有已实现 profile 的并集（与 HTTP 服务端默认集一致）。
fn all_implemented_profiles() -> Vec<Profile> {
    vec![
        Profile::Core,
        Profile::History,
        Profile::Annotation,
        Profile::Collab,
        Profile::Structure,
        Profile::Retouch,
    ]
}

/// 建议预览（不应用）：逐步校验并归类，供人工/AI 在应用前审阅。
fn read_preview_suggestion(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let suggestion_id = optional_str(args, "suggestion_id");
    let patch = if let Some(patch) = args.get("patch") {
        patch.as_array().cloned().ok_or_else(|| {
            err_detail!(InvalidArgument, "patch 必须是数组")
        })?
    } else {
        let Some(suggestion_id) = suggestion_id.clone() else {
            return Err(err_detail!(InvalidArgument, "需要 suggestion_id 或 patch"));
        };
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        let atom = document.log().get(&suggestion_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("建议 {suggestion_id} 不在日志中"))
        })?;
        if atom.kind != AtomKind::Suggest {
            return Err(err_detail!(InvalidArgument, format!("{suggestion_id} 不是建议（suggest）原子")));
        }
        atom.payload
            .get("patch")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let registry = ToolRegistry::with_profiles(&all_implemented_profiles());
    let mut steps = Vec::new();
    let mut invalid = 0usize;
    let mut aggregate_affects = "none";
    let mut aggregate_region: Option<Bbox> = None;
    let (mut known_layers, mut known_objects) = {
        let state = document_state(ctx)?;
        let layers: BTreeSet<String> = state
            .alive_layers()
            .iter()
            .map(|layer| layer.id.clone())
            .collect();
        let objects: BTreeSet<String> = state
            .alive_objects()
            .iter()
            .map(|object| object.id.clone())
            .collect();
        (layers, objects)
    };
    for (index, step) in patch.iter().enumerate() {
        let tool = step
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let step_args = step.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let (affects, region) = estimate_step_impact(&tool, &step_args);
        let mut entry = json!({
            "index": index,
            "tool": tool,
            "class": tool_class(&tool),
            "affects": affects,
            "estimated_region": region.map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]),
            "layer_id": step_args.get("layer_id").cloned().unwrap_or(Value::Null),
            "object_id": step_args.get("object_id").cloned().unwrap_or(Value::Null),
        });
        match affects {
            "document" => aggregate_affects = "document",
            "layer" if aggregate_affects != "document" => aggregate_affects = "layer",
            "region" if aggregate_affects == "none" => aggregate_affects = "region",
            _ => {}
        }
        if let Some(bbox) = region {
            aggregate_region = Some(match aggregate_region {
                Some(existing) => existing.union(&bbox),
                None => bbox,
            });
        }
        match check_single_step(
            &registry,
            &tool,
            &step_args,
            &mut known_layers,
            &mut known_objects,
        ) {
            Ok(()) => entry["valid"] = json!(true),
            Err(error) => {
                invalid += 1;
                entry["valid"] = json!(false);
                entry["error"] = json!(format!("{:?}", error.context.detail));
            }
        }
        steps.push(entry);
    }
    Ok(json!({
        "suggestion_id": suggestion_id,
        "steps": steps,
        "total_steps": patch.len(),
        "invalid_steps": invalid,
        "applicable": invalid == 0 && !patch.is_empty(),
        "estimated_dirty": aggregate_affects,
        "estimated_region": aggregate_region.map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]),
        "notes": "静态检查：工具存在性、mutating、参数形状与效果类取值范围；\
                  个别工具的运行期限制（如外扩上限）在应用时最终判定",
    }))
}

/// 预览里补充执行的「效果类参数」校验（与处理器共用同一函数，避免两条标准漂移）。
fn preview_effect_check(tool: &str, args: &Value) -> Result<()> {
    let (kind, key) = match tool {
        "add_adjustment" => (EffectKind::Adjustment, "adjustment_type"),
        "add_filter" => (EffectKind::Filter, "filter_name"),
        _ => return Ok(()),
    };
    let Some(name) = args.get(key).and_then(Value::as_str) else {
        return Ok(());
    };
    let params = args.get("params").cloned().unwrap_or_else(|| json!({}));
    validate_effect(kind, name, &params)
}

/// 建议的作用域：整层/整文档级别、区域并集、以及涉及的图层与对象 id。
struct SuggestScope {
    /// `document` / `layer` / `region` / `none`。
    affects: &'static str,
    /// 区域并集。
    region: Option<Bbox>,
    /// 涉及的图层 id。
    layers: BTreeSet<String>,
    /// 涉及的对象 id。
    objects: BTreeSet<String>,
}

/// 由 patch 推导作用域（复用逐步的影响预估，保证与预览口径一致）。
fn suggestion_scope(patch: &[Value]) -> SuggestScope {
    let mut scope = SuggestScope {
        affects: "none",
        region: None,
        layers: BTreeSet::new(),
        objects: BTreeSet::new(),
    };
    for step in patch {
        let Some(object) = step.as_object() else {
            continue;
        };
        let tool = object
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let args = object
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let (affects, region) = estimate_step_impact(tool, &args);
        match affects {
            "document" => scope.affects = "document",
            "layer" if scope.affects != "document" => scope.affects = "layer",
            "region" if scope.affects == "none" => scope.affects = "region",
            _ => {}
        }
        if let Some(bbox) = region {
            scope.region = Some(match scope.region {
                Some(existing) => existing.union(&bbox),
                None => bbox,
            });
        }
        if let Some(layer_id) = args.get("layer_id").and_then(Value::as_str) {
            scope.layers.insert(layer_id.to_owned());
        }
        if let Some(object_id) = args.get("object_id").and_then(Value::as_str) {
            scope.objects.insert(object_id.to_owned());
        }
    }
    scope
}

/// 两条建议是否冲突：同图层（层/文档级）、同对象、或区域相交。
fn scopes_conflict(a: &SuggestScope, b: &SuggestScope) -> Option<String> {
    if a.affects == "document" || b.affects == "document" {
        return Some("两者之一会改变图层结构（整文档失效）".to_owned());
    }
    if !a.objects.is_disjoint(&b.objects) {
        return Some("两者修改同一个对象".to_owned());
    }
    let layer_level = |scope: &SuggestScope| scope.affects == "layer";
    if layer_level(a) || layer_level(b) {
        if !a.layers.is_disjoint(&b.layers) {
            return Some("同图层上存在作用于整层的改动（调整/滤镜）".to_owned());
        }
        if layer_level(a) && !a.layers.is_disjoint(&b.layers) {
            return Some("一方作用于整层，另一方也改动该层".to_owned());
        }
    }
    match (a.region, b.region) {
        (Some(left), Some(right)) if left.intersects(&right) => {
            Some("两者的影响区域相交".to_owned())
        }
        _ => None,
    }
}

/// 单步校验：工具存在且 mutating、参数形状、效果类取值范围、引用顺序。
fn check_single_step(
    registry: &ToolRegistry,
    tool: &str,
    args: &Value,
    layers: &mut BTreeSet<String>,
    objects: &mut BTreeSet<String>,
) -> Result<()> {
    let spec = registry.get(tool).ok_or_else(|| {
        err_detail!(InvalidArgument, format!("未知工具 {tool}"))
    })?;
    if !spec.mutating {
        return Err(err_detail!(InvalidArgument, format!("{tool} 是只读工具，不能作为补丁步骤")));
    }
    validate_args(spec, args)?;
    preview_effect_check(tool, args)?;
    check_step_order(tool, args, layers, objects)
}

/// 接受前的**全量预检**：任一步不合法就整体拒绝，避免「部分应用」。
fn preflight_patch(ctx: &mut ToolContext<'_>, patch: &[Value]) -> Result<()> {
    let registry = ToolRegistry::with_profiles(&all_implemented_profiles());
    let (mut layers, mut objects) = {
        let state = document_state(ctx)?;
        (
            state
                .alive_layers()
                .iter()
                .map(|layer| layer.id.clone())
                .collect::<BTreeSet<String>>(),
            state
                .alive_objects()
                .iter()
                .map(|object| object.id.clone())
                .collect::<BTreeSet<String>>(),
        )
    };
    for step in patch {
        let tool = step.get("tool").and_then(Value::as_str).ok_or_else(|| {
            err_detail!(InvalidArgument, "补丁步骤缺少 tool")
        })?;
        let args = step.get("arguments").cloned().unwrap_or_else(|| json!({}));
        check_single_step(&registry, tool, &args, &mut layers, &mut objects)?;
    }
    Ok(())
}

/// 按 patch 顺序检查引用有效性，并更新「已知图层/对象」集合。
fn check_step_order(
    tool: &str,
    args: &Value,
    layers: &mut BTreeSet<String>,
    objects: &mut BTreeSet<String>,
) -> Result<()> {
    let layer_id = args.get("layer_id").and_then(Value::as_str);
    let object_id = args.get("object_id").and_then(Value::as_str);
    let creates_layer = tool == "create_layer";
    let creates_object = matches!(
        tool,
        "create_object"
            | "import_image"
            | "draw_stroke"
            | "draw_shape"
            | "draw_text"
            | "fill"
            | "erase"
            | "retouch"
            | "liquify"
            | "clone_stamp"
            | "heal_stamp"
            | "smudge"
            | "patch"
            | "add_adjustment"
            | "add_filter"
    );
    let deletes_layer = tool == "delete_layer";
    let deletes_object = matches!(tool, "delete_object" | "tombstone");

    if !creates_layer && !deletes_layer {
        if let Some(layer_id) = layer_id {
            if !layers.contains(layer_id) {
                return Err(err_detail!(ReferenceNotFound, format!("该步骤引用的图层 {layer_id} 在此时尚未创建（补丁顺序问题）")));
            }
        }
    }
    if !creates_object && !deletes_object {
        if let Some(object_id) = object_id {
            if !objects.contains(object_id) {
                return Err(err_detail!(ReferenceNotFound, format!("该步骤引用的对象 {object_id} 在此时不存在（补丁顺序问题）")));
            }
        }
    }
    if creates_layer {
        if let Some(layer_id) = layer_id {
            layers.insert(layer_id.to_owned());
        }
    }
    if creates_object {
        if let Some(object_id) = object_id {
            objects.insert(object_id.to_owned());
        }
    }
    if deletes_layer {
        if let Some(layer_id) = layer_id {
            layers.remove(layer_id);
        }
    }
    if deletes_object {
        if let Some(object_id) = object_id {
            objects.remove(object_id);
        }
    }
    Ok(())
}

/// 预估某一步骤的影响范围（按内核真实的 dirty 语义推导）。
fn estimate_step_impact(tool: &str, args: &Value) -> (&'static str, Option<Bbox>) {
    let number = |key: &str| args.get(key).and_then(Value::as_f64);
    let data = args.get("data");
    let lookup = |key: &str| -> Option<&Value> {
        args.get(key)
            .or_else(|| data.and_then(|data| data.get(key)))
    };
    let points_bbox = |margin: f64| -> Option<Bbox> {
        let points = lookup("points")?.as_array()?;
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for point in points {
            let pair = point.as_array()?;
            let x = pair.first()?.as_f64()?;
            let y = pair.get(1)?.as_f64()?;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        if !min_x.is_finite() {
            return None;
        }
        let margin = margin.max(0.0);
        Some(Bbox::new(
            min_x - margin,
            min_y - margin,
            (max_x - min_x) + margin * 2.0,
            (max_y - min_y) + margin * 2.0,
        ))
    };
    let region_bbox = || -> Option<Bbox> {
        args.get("region")
            .and_then(Bbox::from_value)
            .or_else(|| lookup("bbox").and_then(Bbox::from_value))
            .or_else(|| {
                data.and_then(|data| data.get("geometry"))
                    .and_then(|geometry| geometry.get("bbox"))
                    .and_then(Bbox::from_value)
            })
            .or_else(|| {
                let (x, y) = (number("x")?, number("y")?);
                Some(Bbox::new(x, y, number("w")?, number("h")?))
            })
    };
    if matches!(
        tool,
        "create_layer" | "reorder_layers" | "reorder_objects" | "delete_layer"
    ) {
        return ("document", None);
    }
    if tool.starts_with("add_adjustment")
        || tool.starts_with("add_filter")
        || tool.starts_with("update_adjustment")
        || tool.starts_with("update_filter")
    {
        return ("layer", None);
    }
    if tool == "set_property" {
        let key = args.get("key").and_then(Value::as_str).unwrap_or_default();
        return match key {
            "z_index" | "visible" | "layer_id" | "mask_id" | "style_id" | "type" => ("layer", None),
            _ => ("region", object_bbox_from_args(args)),
        };
    }
    if tool.starts_with("clone_stamp") || tool.starts_with("heal_stamp") || tool == "smudge" {
        let size = number("size").unwrap_or(24.0);
        let reach = number("source_offset")
            .map(f64::abs)
            .unwrap_or(0.0)
            .max(number("smudge_length").unwrap_or(0.0));
        return ("region", points_bbox(size / 2.0 + reach + 2.0));
    }
    if tool.starts_with("liquify") {
        let size = number("size").unwrap_or(80.0);
        let strength = number("strength").unwrap_or(0.5).abs().min(2.0);
        return ("region", points_bbox(size / 2.0 + strength * size + 2.0));
    }
    if tool == "patch" {
        let width = args
            .get("source_region")
            .and_then(Bbox::from_value)
            .map(|bbox| bbox.w)
            .unwrap_or(0.0);
        let height = args
            .get("source_region")
            .and_then(Bbox::from_value)
            .map(|bbox| bbox.h)
            .unwrap_or(0.0);
        let target = args.get("target").and_then(Value::as_array);
        return match target {
            Some(pair) => {
                let x = pair.first().and_then(Value::as_f64).unwrap_or(0.0);
                let y = pair.get(1).and_then(Value::as_f64).unwrap_or(0.0);
                ("region", Some(Bbox::new(x, y, width, height)))
            }
            None => ("region", None),
        };
    }
    if tool.starts_with("draw_") || tool == "fill" || tool == "erase" || tool == "import_image" {
        let size = number("size").unwrap_or(0.0);
        return ("region", points_bbox(size / 2.0 + 2.0).or_else(region_bbox));
    }
    if tool.starts_with("move_") || tool == "transform" || tool.starts_with("delete_") {
        return ("region", object_bbox_from_args(args));
    }
    if tool.starts_with("create_mask") {
        return ("layer", None);
    }
    ("unknown", None)
}

/// 从 `object_id` 参数推导对象包围盒（拿不到就用 `region`/`bbox` 参数兜底）。
fn object_bbox_from_args(args: &Value) -> Option<Bbox> {
    args.get("region")
        .and_then(Bbox::from_value)
        .or_else(|| args.get("bbox").and_then(Bbox::from_value))
}

/// 补丁步骤的粗分类（供预览展示；精确影响范围在应用时由内核计算）。
fn tool_class(tool: &str) -> &'static str {
    if tool.starts_with("add_adjustment")
        || tool.starts_with("add_filter")
        || tool.starts_with("update_adjustment")
        || tool.starts_with("update_filter")
    {
        "effect"
    } else if tool.starts_with("clone_stamp")
        || tool.starts_with("heal_stamp")
        || tool == "smudge"
        || tool == "patch"
        || tool.starts_with("liquify")
    {
        "retouch"
    } else if tool.starts_with("draw_")
        || tool == "fill"
        || tool == "erase"
        || tool.starts_with("move_")
        || tool == "transform"
    {
        "geometry"
    } else if tool.starts_with("create_")
        || tool.starts_with("reorder_")
        || tool == "set_property"
        || tool.starts_with("delete_")
    {
        "structure"
    } else {
        "other"
    }
}

/// 接受建议：按序重放 patch（设计 12.6：`accept_suggestion → reapply`）。
fn write_accept_suggestion(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let suggestion_id = require_str(args, "suggestion_id")?;
    accept_one(ctx, &suggestion_id)
}

/// 批量接受：逐条尝试，**不因个别失败中断**，逐条报告结果。
fn write_accept_suggestions(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let ids = require_array(args, "suggestion_ids")?;
    if ids.is_empty() {
        return Err(err_detail!(InvalidArgument, "suggestion_ids 不能为空"));
    }
    if ids.len() > 64 {
        return Err(err_detail!(InvalidArgument, format!("一次最多接受 64 条建议（收到 {}）", ids.len())));
    }
    let mut accepted = 0usize;
    let mut results = Vec::new();
    for value in ids {
        let Some(id) = value.as_str() else {
            results.push(json!({"suggestion_id": value, "ok": false, "error": "id 必须是字符串"}));
            continue;
        };
        match accept_one(ctx, id) {
            Ok(result) => {
                accepted += 1;
                results.push(json!({
                    "suggestion_id": id,
                    "ok": true,
                    "applied_atom_ids": result["applied_atom_ids"],
                    "resolved_annotations": result["resolved_annotations"],
                }));
            }
            Err(error) => results.push(json!({
                "suggestion_id": id,
                "ok": false,
                "error_code": error.code.as_str(),
                "detail": error.context.detail,
            })),
        }
    }
    Ok(json!({
        "results": results,
        "accepted": accepted,
        "failed": results.len() - accepted,
        "pending_annotations": 0,
    }))
}

/// 接受单条建议：查找 patch → 重放 → 提交接受原子 → 更新关联标注。
fn accept_one(ctx: &mut ToolContext<'_>, suggestion_id: &str) -> Result<Value> {
    let suggestion_id = suggestion_id.to_owned();
    let (patch, annotation_id) = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        let atom = document.log().get(&suggestion_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("建议 {suggestion_id} 不在日志中"))
            .with_atom(suggestion_id.clone())
        })?;
        if atom.kind != AtomKind::Suggest {
            return Err(err_detail!(InvalidArgument, format!("{suggestion_id} 是 {} 原子，不是建议（suggest）", atom.kind)));
        }
        let patch = atom
            .payload
            .get("patch")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let annotation_id = atom
            .payload
            .get("annotation_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        (patch, annotation_id)
    };
    if patch.is_empty() {
        return Err(err_detail!(InvalidArgument, "建议没有可重放的步骤"));
    }
    let (accepted_by, rejected_by) = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        let mut accepted_by = None;
        let mut rejected_by = None;
        for atom in document.log().iter() {
            let target = atom.payload.get("target_atom_id").and_then(Value::as_str);
            if target != Some(suggestion_id.as_str()) {
                continue;
            }
            match atom.kind {
                AtomKind::AcceptSuggestion => accepted_by = Some(atom.id.clone()),
                AtomKind::RejectSuggestion => rejected_by = Some(atom.id.clone()),
                _ => {}
            }
        }
        (accepted_by, rejected_by)
    };
    if let Some(accept_atom) = accepted_by {
        return Ok(json!({
            "suggestion_id": suggestion_id,
            "applied_atom_ids": Vec::<String>::new(),
            "accept_atom_id": accept_atom,
            "resolved_annotations": Vec::<Value>::new(),
            "already_accepted": true,
            "note": "该建议此前已被接受，本次不重复施加效果",
        }));
    }
    if let Some(reject_atom) = rejected_by {
        return Err(err_detail!(PreconditionFailed, format!("建议 {suggestion_id} 已被拒绝（原子 {reject_atom}），不能接受已拒绝的建议")));
    }
    preflight_patch(ctx, &patch)?;
    let registry = ToolRegistry::with_profiles(&all_implemented_profiles());
    let mut applied: Vec<String> = Vec::new();
    for (index, step) in patch.iter().enumerate() {
        let tool = step.get("tool").and_then(Value::as_str).unwrap_or_default();
        let step_args = step.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let spec = registry.get(tool).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("patch[{index}] 引用了未知工具 {tool}"))
        })?;
        validate_args(spec, &step_args)?;
        let value = dispatch(spec, ctx, &step_args)?;
        if let Some(atom_id) = value.get("atom_id").and_then(Value::as_str) {
            applied.push(atom_id.to_owned());
        }
    }
    let result = ctx.commit(
        AtomKind::AcceptSuggestion,
        json!({
            "target_atom_id": suggestion_id,
            "applied_atom_ids": applied,
            "annotation_id": annotation_id,
        }),
    )?;
    let accept_atom = result.atom_id.clone();
    let (resolved, pending) = {
        let document = ctx.workspace.document_mut(&ctx.doc_id).map_err(|_| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        let filter = AnnotationFilter {
            status: Some(AnnotationStatus::Pending),
            suggestion_id: Some(suggestion_id.clone()),
            ..AnnotationFilter::default()
        };
        let ids: Vec<String> = document
            .annotations()
            .list(&filter)
            .into_iter()
            .map(|annotation| annotation.id)
            .collect();
        let mut resolved = Vec::new();
        for id in ids {
            resolved.push(document.annotations_mut().resolve(
                &id,
                Some(accept_atom.clone()),
                ctx.now,
            )?);
        }
        (resolved, document.annotations().pending_count())
    };
    Ok(json!({
        "suggestion_id": suggestion_id,
        "applied_atom_ids": applied,
        "accept_atom_id": accept_atom,
        "resolved_annotations": resolved,
        "pending_annotations": pending,
    }))
}

/// 拒绝建议：提交 `reject_suggestion` 原子记录原因，并把引用它的标注置为 rejected。
fn write_reject_suggestion(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let suggestion_id = require_str(args, "suggestion_id")?;
    let reason = optional_str(args, "reason").unwrap_or_default();
    reject_one(ctx, &suggestion_id, &reason)
}

/// 批量拒绝：与批量接受对称 —— **逐条尝试、个别失败不中断**，逐条返回结果。
fn write_reject_suggestions(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let ids = require_array(args, "suggestion_ids")?;
    if ids.is_empty() {
        return Err(err_detail!(InvalidArgument, "suggestion_ids 不能为空"));
    }
    if ids.len() > 64 {
        return Err(err_detail!(InvalidArgument, format!("一次最多拒绝 64 条建议（收到 {}）", ids.len())));
    }
    let reason = optional_str(args, "reason").unwrap_or_default();
    let mut rejected = 0usize;
    let mut results = Vec::new();
    for value in ids {
        let Some(id) = value.as_str() else {
            results.push(json!({"suggestion_id": value, "ok": false, "error": "id 必须是字符串"}));
            continue;
        };
        match reject_one(ctx, id, &reason) {
            Ok(result) => {
                rejected += 1;
                results.push(json!({
                    "suggestion_id": id,
                    "ok": true,
                    "already_rejected": result["already_rejected"],
                    "rejected_annotations": result["rejected_annotations"],
                }));
            }
            Err(error) => results.push(json!({
                "suggestion_id": id,
                "ok": false,
                "error_code": error.code.as_str(),
                "detail": error.context.detail,
            })),
        }
    }
    Ok(json!({
        "results": results,
        "rejected": rejected,
        "failed": results.len() - rejected,
    }))
}

/// 拒绝单条建议（含状态闸门，与接受侧镜像）。
fn reject_one(ctx: &mut ToolContext<'_>, suggestion_id: &str, reason: &str) -> Result<Value> {
    {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        let atom = document.log().get(suggestion_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("建议 {suggestion_id} 不在日志中"))
            .with_atom(suggestion_id.to_owned())
        })?;
        if atom.kind != AtomKind::Suggest {
            return Err(err_detail!(InvalidArgument, format!("{suggestion_id} 是 {} 原子，不是建议（suggest）", atom.kind)));
        }
    }
    let (accepted_by, rejected_by) = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        let mut accepted_by = None;
        let mut rejected_by = None;
        for atom in document.log().iter() {
            if atom.payload.get("target_atom_id").and_then(Value::as_str) != Some(suggestion_id) {
                continue;
            }
            match atom.kind {
                AtomKind::AcceptSuggestion => accepted_by = Some(atom.id.clone()),
                AtomKind::RejectSuggestion => rejected_by = Some(atom.id.clone()),
                _ => {}
            }
        }
        (accepted_by, rejected_by)
    };
    if let Some(reject_atom) = rejected_by {
        return Ok(json!({
            "suggestion_id": suggestion_id,
            "reason": reason,
            "rejected_annotations": Vec::<Value>::new(),
            "already_rejected": true,
            "reject_atom_id": reject_atom,
            "note": "该建议此前已被拒绝，本次不重复写入",
        }));
    }
    if let Some(accept_atom) = accepted_by {
        return Err(err_detail!(PreconditionFailed, format!("建议 {suggestion_id} 已被接受（原子 {accept_atom}），不能拒绝已接受的建议；如需撤销请用 revert")));
    }
    let result = ctx.commit(
        AtomKind::RejectSuggestion,
        json!({"target_atom_id": suggestion_id, "reason": reason}),
    )?;
    let (rejected_annotations, pending) = {
        let document = ctx.workspace.document_mut(&ctx.doc_id).map_err(|_| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        let filter = AnnotationFilter {
            status: Some(AnnotationStatus::Pending),
            suggestion_id: Some(suggestion_id.to_owned()),
            ..AnnotationFilter::default()
        };
        let ids: Vec<String> = document
            .annotations()
            .list(&filter)
            .into_iter()
            .map(|annotation| annotation.id)
            .collect();
        let mut rejected = Vec::new();
        for id in ids {
            rejected.push(document.annotations_mut().reject(&id, ctx.now)?);
        }
        (rejected, document.annotations().pending_count())
    };
    let _ = result;
    Ok(json!({
        "suggestion_id": suggestion_id,
        "reason": reason,
        "rejected_annotations": rejected_annotations,
        "pending_annotations": pending,
        "already_rejected": false,
    }))
}

/// **原子类型的统一拼法** ✓ —— 返回 **snake_case** ✓（`create_layer` ✓、`comment` ✓），
fn kind_label(kind: &AtomKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{kind:?}"))
}

/// **`new_document` 回执的 root 标识**：只给**标识**，绝不给**原始路径**。
fn root_identifier(workspace: &Workspace) -> String {
    match workspace.root_path() {
        Some(root) => {
            let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
            let mut hex = String::with_capacity(64);
            for byte in Sha256::digest(canonical.to_string_lossy().as_bytes()) {
                hex.push_str(&format!("{byte:02x}"));
            }
            format!("sha256:{hex}")
        }
        None => "in_memory".to_owned(),
    }
}

/// **`new_document`** ✓ —— 一键得到一块**空白画布** ✓（真实用户 §六-4 ✓）。
fn write_new_document(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let doc_id = optional_str(args, "doc_id").unwrap_or_else(|| ctx.doc_id.clone());
    let root_id = root_identifier(ctx.workspace);
    let width = optional_count(args, "width")?.map(|value| value.clamp(1, 65536) as u32);
    let height = optional_count(args, "height")?.map(|value| value.clamp(1, 65536) as u32);
    let background = match args.get("background") {
        Some(value) if !value.is_null() => {
            let channel = |name: &str, fallback: i64| {
                value
                    .get(name)
                    .and_then(Value::as_i64)
                    .unwrap_or(fallback)
                    .clamp(0, 255)
            };
            json!({
                "r": channel("r", 255),
                "g": channel("g", 255),
                "b": channel("b", 255),
                "a": channel("a", 255),
            })
        }
        _ => json!({"r": 255, "g": 255, "b": 255, "a": 255}),
    };
    let mode: &str =
        match args.get("mode") {
            None | Some(Value::Null) => "open",
            Some(Value::String(value)) => match value.as_str() {
                "open" | "create" | "reset" => value.as_str(),
                _ => return Err(err_detail!(InvalidArgument, "mode 只能是 open / create / reset（缺省 open：已存在⇒打开，不存在⇒新建）")),
            },
            Some(_) => {
                return Err(err_detail!(InvalidArgument, "mode 必须是字符串 open / create / reset（缺省 open）"))
            }
        };
    let mut reset_deleted = false;
    if mode != "open"
        && ctx.workspace.document_exists(&doc_id)
        && ctx.workspace.open_document(&doc_id).is_ok()
    {
        if mode == "create" {
            return Err(err_detail!(PreconditionFailed, format!("文档 {doc_id} 已存在 ⇒ 本次没有打开、也没有清空；要续画请用 mode=open（或不传 mode），要清空重建请用 mode=reset")));
        }
        crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &doc_id)?;
        ctx.workspace.delete_document(&doc_id)?;
        reset_deleted = true;
    }
    if ctx.workspace.document_exists(&doc_id) {
        if ctx.workspace.open_document(&doc_id).is_ok() {
            let (existing_width, existing_height) = {
                let document = ctx.workspace.document_mut(&doc_id)?;
                let state = document.state();
                (state.width, state.height)
            };
            let blob_integrity = {
                const SCAN_CAP: usize = 4_096;
                let manifest = match ctx.workspace.document(&doc_id) {
                    Some(document) => document.state().active_blob_manifest(),
                    None => std::collections::BTreeSet::new(),
                };
                let referenced = manifest.len();
                let mut missing_sample: Vec<String> = Vec::new();
                let mut missing = 0usize;
                for (index, hash) in manifest.iter().enumerate() {
                    if index >= SCAN_CAP {
                        break;
                    }
                    if !ctx.workspace.store().exists(hash) {
                        missing += 1;
                        if missing_sample.len() < 8 {
                            missing_sample.push(hash.to_string());
                        }
                    }
                }
                json!({
                    "referenced": referenced,
                    "scanned": referenced.min(SCAN_CAP),
                    "missing": missing,
                    "missing_sample": missing_sample,
                })
            };
            let mut ignored = serde_json::Map::new();
            for key in ["width", "height", "background"] {
                if let Some(value) = args.get(key) {
                    if !value.is_null() {
                        ignored.insert(key.to_owned(), value.clone());
                    }
                }
            }
            let mut receipt = json!({
                "ok": true,
                "doc_id": doc_id,
                "root_id": root_id,
                "opened": true,
                "created": false,
                "mode": "open",
                "width": existing_width,
                "height": existing_height,
                "session_document": ctx.doc_id,
                "blob_integrity": blob_integrity,
                "note": "该 doc_id 已存在 ⇒ 本次是**打开**（内容未被清空 ✓）；要一块新画布请换 doc_id；要清空重建请用 mode=reset",
            });
            if !ignored.is_empty() {
                receipt["ignored"] = Value::Object(ignored);
            }
            return Ok(receipt);
        }
    }
    let need = |name: &str, value: Option<u32>| -> Result<u32> {
        value.ok_or_else(|| {
            err_detail!(InvalidArgument, format!("new_document 新建画布时需要 {name} ✓（例如 1024）；若只是想打开已存在的文档，本参数可不传 ✓"))
        })
    };
    let mut request =
        crate::document::NewDocument::new(&doc_id, need("width", width)?, need("height", height)?);
    request.background = background;
    ctx.workspace
        .create_document(request, &ctx.actor, &ctx.session)
        .map_err(|error| {
            let detail = error.context.detail.clone().unwrap_or_default();
            if detail.contains("已打开") {
                err_detail!(PreconditionFailed, format!("文档 {doc_id} 已经打开 ⇒ 换一个 doc_id 就是一块新画布（例如 {doc_id}-2）；本工具不会清空已存在的文档"))
                .with_atom(error.context.atom_id.clone().unwrap_or_default())
            } else {
                error
            }
        })?;
    let default_layer = "layer_default";
    let mut receipt = json!({
        "doc_id": doc_id,
        "root_id": root_id,
        "mode": mode,
        "created": true,
        "opened": false,
        "width": width,
        "height": height,
        "blank": true,
        "default_layer": default_layer,
        "session_document": ctx.doc_id,
        "next": format!(
            "后续请求请把 ?doc={} 换成 ?doc={}（会话归属在客户端；本工具不会替你切）",
            ctx.doc_id, doc_id
        ),
    });
    if reset_deleted {
        receipt["reset"] = json!(true);
    }
    Ok(receipt)
}

/// **`medium_stroke`** ✓ —— 用**介质插件**画一笔 ✓（真实用户 P1-3 要的那件事 ✓）。
fn parse_symmetry_arg(args: &Value) -> Result<yanshi_render::Symmetry> {
    let name = optional_str(args, "symmetry").unwrap_or_else(|| "none".to_owned());
    match name.as_str() {
        "none" => Ok(yanshi_render::Symmetry::None),
        "vertical" => Ok(yanshi_render::Symmetry::Vertical),
        "horizontal" => Ok(yanshi_render::Symmetry::Horizontal),
        other => Err(err_detail!(InvalidArgument, format!("symmetry 只支持 none／vertical／horizontal（给了 {other}）"))),
    }
}

/// **★ 把一块 RGBA 按画布中心线镜像 ✗ ★**（**第 253 轮 ✓）
fn mirror_rgba(rgba: &[u8], width: u32, height: u32, symmetry: yanshi_render::Symmetry) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u8; rgba.len()];
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = match symmetry {
                yanshi_render::Symmetry::Vertical => (w - 1 - x, y),
                yanshi_render::Symmetry::Horizontal => (x, h - 1 - y),
                yanshi_render::Symmetry::None => (x, y),
            };
            let dst = (y * w + x) * 4;
            let src = (sy * w + sx) * 4;
            if src + 4 <= rgba.len() && dst + 4 <= out.len() {
                out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
            }
        }
    }
    out
}

/// **★ 介质笔触的"每点颜色"（P1 缺口修复）★**（第 254 轮）
type DenseStrokeGradient = (Vec<(f64, f64, f64)>, Vec<[f32; 4]>);

fn medium_gradient_points(
    points: &[(f64, f64, f64)],
    color: [f32; 4],
    to: [u8; 3],
    mixing: yanshi_render::color::ColorMixing,
) -> DenseStrokeGradient {
    let from = [
        (color[0] * 255.0).round().clamp(0.0, 255.0) as u8,
        (color[1] * 255.0).round().clamp(0.0, 255.0) as u8,
        (color[2] * 255.0).round().clamp(0.0, 255.0) as u8,
    ];
    const SUBDIVISIONS: usize = 24;
    let mut dense_points: Vec<(f64, f64, f64)> = Vec::with_capacity(points.len() * SUBDIVISIONS);
    let mut dense_colors: Vec<[f32; 4]> = Vec::with_capacity(points.len() * SUBDIVISIONS);
    let total = points.len().saturating_sub(1).max(1) as f32;
    for (index, point) in points.iter().enumerate() {
        if index > 0 {
            let previous = points[index - 1];
            for step in 1..SUBDIVISIONS {
                let t = step as f64 / SUBDIVISIONS as f64;
                dense_points.push((
                    previous.0 + (point.0 - previous.0) * t,
                    previous.1 + (point.1 - previous.1) * t,
                    previous.2 + (point.2 - previous.2) * t,
                ));
                dense_colors.push(mixed_color(
                    mixing,
                    from,
                    to,
                    ((index - 1) as f32 + t as f32) / total,
                    color[3],
                ));
            }
        }
        dense_points.push(*point);
        dense_colors.push(mixed_color(
            mixing,
            from,
            to,
            index as f32 / total,
            color[3],
        ));
    }
    (dense_points, dense_colors)
}

/// 一次混色（byte 空间 → 0..1 单位 ✓）；`alpha` 保持整笔的 alpha ✓。
fn mixed_color(
    mixing: yanshi_render::color::ColorMixing,
    from: [u8; 3],
    to: [u8; 3],
    t: f32,
    alpha: f32,
) -> [f32; 4] {
    let mixed = yanshi_render::color::mix_colors(mixing, from, to, t.clamp(0.0, 1.0));
    [
        f32::from(mixed[0]) / 255.0,
        f32::from(mixed[1]) / 255.0,
        f32::from(mixed[2]) / 255.0,
        alpha,
    ]
}

fn write_medium_stroke(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let medium = require_str(args, "medium")?;
    let raw_points = args
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            err_detail!(InvalidArgument, "points 必须是数组：[[x,y], [x,y,pressure?], ...]")
        })?;
    let mut points = Vec::with_capacity(raw_points.len());
    for (index, item) in raw_points.iter().enumerate() {
        let pair = item.as_array().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("第 {index} 个点不是数组 ⇒ 应形如 [x, y] 或 [x, y, pressure]"))
        })?;
        let x = pair.first().and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("第 {index} 个点缺 x"))
        })?;
        let y = pair.get(1).and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("第 {index} 个点缺 y"))
        })?;
        let pressure = pair.get(2).and_then(Value::as_f64).unwrap_or(1.0);
        points.push((x, y, pressure));
    }
    let size_requested = args.get("size").and_then(Value::as_f64).unwrap_or(24.0);
    let max_dab = yanshi_medium_host::MEDIUMS
        .iter()
        .find(|spec| spec.id == medium.as_str())
        .map(|spec| spec.max_dab as f64);
    let size = match max_dab {
        Some(cap) if size_requested > cap => cap,
        _ => size_requested,
    };
    let size_clamped = size < size_requested;
    let load = args.get("load").and_then(Value::as_f64).unwrap_or(1.0);
    let wetness = args.get("wetness").and_then(Value::as_f64).unwrap_or(0.4);
    let texture = args.get("texture").and_then(Value::as_f64).unwrap_or(0.0);
    let points = if optional_bool(args, "smooth").unwrap_or(false) {
        smooth_stroke_points(&points)
    } else {
        points
    };
    let color_space = parse_color_space_arg(args)?;
    let color = match args.get("color") {
        Some(value) if !value.is_null() => {
            let bytes = brush_color_to_srgb_bytes_with_space(value, color_space)?;
            [
                f32::from(bytes[0]) / 255.0,
                f32::from(bytes[1]) / 255.0,
                f32::from(bytes[2]) / 255.0,
                value
                    .get("a")
                    .and_then(Value::as_f64)
                    .map(|v| (v / 255.0) as f32)
                    .unwrap_or(1.0),
            ]
        }
        _ => [0.0, 0.0, 0.0, 1.0],
    };
    let (planned, _, _) = yanshi_medium_host::plan_region(&points, size)?;
    let (canvas_width, canvas_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| {
            (
                document.state().width as f64,
                document.state().height as f64,
            )
        })
        .unwrap_or((0.0, 0.0));
    let inside = |span: (f64, f64), limit: f64| -> f64 {
        let (start, length) = span;
        (start + length).min(limit).max(start).min(limit) - start.max(0.0)
    };
    let inside_area = if canvas_width > 0.0 && canvas_height > 0.0 {
        inside((planned.x, planned.w), canvas_width) * inside((planned.y, planned.h), canvas_height)
    } else {
        planned.w * planned.h
    };
    let outside_fraction = if planned.w * planned.h > 0.0 {
        (1.0 - inside_area / (planned.w * planned.h)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let base = ctx
        .workspace
        .render_region_raw(&ctx.doc_id, planned)
        .ok()
        .map(|(width, height, pixels)| {
            if width as usize == planned.w as usize && height as usize == planned.h as usize {
                pixels
            } else {
                Vec::new()
            }
        })
        .filter(|pixels| !pixels.is_empty());

    let (points, point_colors) = match args.get("color_to") {
        Some(value) if !value.is_null() => {
            let bytes = brush_color_to_srgb_bytes_with_space(value, color_space)?;
            let mixing = yanshi_render::color::ColorMixing::parse(
                args.get("color_mixing")
                    .and_then(Value::as_str)
                    .unwrap_or("rgb"),
            )
            .unwrap_or(yanshi_render::color::ColorMixing::Rgb);
            let (dense_points, colors) =
                medium_gradient_points(&points, color, [bytes[0], bytes[1], bytes[2]], mixing);
            (dense_points, Some(colors))
        }
        _ => (points, None),
    };

    let (region, rgba) = yanshi_medium_host::paint_stroke_over(
        &medium,
        &points,
        yanshi_medium_host::StrokeSettings {
            size,
            color,
            load,
            wetness,
            texture,
            point_colors,
        },
        base.as_deref(),
    )?;
    let symmetry = parse_symmetry_arg(args)?;
    let composite = ctx.workspace.store().put(&rgba)?;
    let spec = yanshi_medium_host::spec(&medium).expect("paint_stroke 已经校验过介质名");
    let object_id = optional_str(args, "object_id");
    let mut import_args = json!({
        "layer_id": layer_id,
        "bitmap": {
            "blob_hash": composite.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": region.x, "y": region.y, "w": region.w, "h": region.h},
        "medium": {"id": spec.id, "version": spec.version},
    });
    if let Some(object_id) = object_id {
        import_args["object_id"] = json!(object_id);
    }
    let mut value = write_import_image(ctx, &import_args)?;
    for (key, source) in [
        ("color", args.get("color")),
        ("color_to", args.get("color_to")),
    ] {
        if let Some(source) = source.filter(|value| !value.is_null()) {
            if let Some(alpha) = hex_alpha_dropped(source) {
                let note = format!(
                    "`{key}` 用的 `#RRGGBBAA` 带半透明 alpha（{alpha}/255）⇒ 介质颜色只取 RGB，\
                     这个 alpha **被忽略**（画面不会变透明）；透明度请用 `opacity` 参数"
                );
                match value.get_mut("warnings") {
                    Some(Value::Array(items)) => items.push(json!(note)),
                    _ => value["warnings"] = json!([note]),
                }
            }
        }
    }
    if symmetry != yanshi_render::Symmetry::None {
        let mirrored = mirror_rgba(&rgba, planned.w as u32, planned.h as u32, symmetry);
        let mirrored_blob = ctx.workspace.store().put(&mirrored)?;
        let mirrored_region = match symmetry {
            yanshi_render::Symmetry::Vertical => json!({
                "x": canvas_width - planned.x - planned.w,
                "y": planned.y,
                "w": planned.w,
                "h": planned.h,
            }),
            _ => json!({
                "x": planned.x,
                "y": canvas_height - planned.y - planned.h,
                "w": planned.w,
                "h": planned.h,
            }),
        };
        let mut mirrored_args = json!({
            "layer_id": layer_id,
            "bitmap": {
                "blob_hash": mirrored_blob.to_string(),
                "size": mirrored.len(),
                "mime_type": "image/x-yanshi-raw",
            },
            "region": mirrored_region,
            "medium": {"id": spec.id, "version": spec.version},
        });
        if let Some(object_id) = optional_str(args, "object_id") {
            mirrored_args["object_id"] = json!(format!("{object_id}_mirror"));
        }
        write_import_image(ctx, &mirrored_args)?;
        value["symmetry"] = json!(format!("{symmetry:?}").to_ascii_lowercase());
    }
    value["medium"] = json!({"id": spec.id, "version": spec.version});
    value["dabs"] = json!(points.len());
    let PaintedDelta {
        painted: painted_pixels,
        delta_max: paint_delta,
        footprint: ink_footprint_pixels,
        mass: ink_mass,
        distribution: paint_distribution,
    } = count_painted_and_delta(base.as_deref(), &rgba);
    value["size_requested"] = json!(size_requested);
    value["size_used"] = json!(size);
    if size_clamped {
        value["size_clamped"] = json!(true);
        value["size_clamp_note"] = json!(format!(
            "请求 size={size_requested} 超过介质的单枚 dab 上限 {} ⇒ 已按上限落笔；\n                 \
             所以 `dirty_bbox` 的尺寸按 {} 算，不是按请求值算（第 1416 轮修：以前返回的包围盒比真实落墨大）",
            max_dab.unwrap_or(f64::NAN),
            size
        ));
        let warning = format!(
            "请求 size={size_requested} 超过上限 {} ⇒ 已夹紧到 size_used={size} 落笔",
            max_dab.unwrap_or(f64::NAN)
        );
        match value.get_mut("warnings") {
            Some(Value::Array(items)) => items.push(json!(warning)),
            _ => value["warnings"] = json!([warning]),
        }
    }
    value["painted_pixels"] = json!(painted_pixels);
    value["painted_pixels_raw"] = json!(painted_pixels);
    value["paint_delta"] = json!(paint_delta);
    value["paint_delta_median"] = json!(paint_distribution.median);
    value["paint_delta_p90"] = json!(paint_distribution.p90);
    value["paint_delta_p99"] = json!(paint_distribution.p99);
    value["changed_pixels"] = json!(paint_distribution.changed_pixels);
    value["ink_footprint_pixels"] = json!(ink_footprint_pixels);
    value["ink_mass"] = json!(ink_mass);
    let (landed_reason, landed) = landed_reason(
        painted_pixels as u64,
        ink_footprint_pixels as u64,
        u64::from(paint_delta),
    );
    value["landed"] = json!(landed);
    value["landed_reason"] = json!(landed_reason);
    value["applied"] = applied_echo(ctx, args);

    value["canvas"] = json!({"width": canvas_width, "height": canvas_height});
    value["outside_fraction"] = json!((outside_fraction * 1000.0).round() / 1000.0);
    if outside_fraction > 0.5 {
        value["coordinate_warning"] = json!(format!(
            "这一笔有 {:.0}% 落在画布之外（画布 {}×{}，这笔的范围 x={} y={} w={} h={}）\
             ⇒ 多半是**坐标空间不一致**：请按画布尺寸给坐标，或先取一次 get_document 确认尺寸",
            outside_fraction * 100.0,
            canvas_width,
            canvas_height,
            planned.x,
            planned.y,
            planned.w,
            planned.h,
        ));
    }
    Ok(value)
}

/// 单通道差值分布（P-15）：同一遍遍历里由 256 桶直方图算出，不另扫一遍。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeltaDistribution {
    /// 改了的像素里，差值的中位值（p50）。
    pub median: u8,
    /// 改了的像素里，差值的 p90。
    pub p90: u8,
    /// 改了的像素里，差值的 p99。
    pub p99: u8,
    /// 改了的像素数（delta > 0 的像素数）。
    pub changed_pixels: u32,
}

/// 256 桶直方图 → 差值分布（P-15；`brush_stroke`／`medium_stroke`／`draw_*` 三处共用）。
pub(crate) fn delta_distribution(hist: &[u32; 256]) -> DeltaDistribution {
    let total: u32 = hist.iter().skip(1).sum();
    if total == 0 {
        return DeltaDistribution::default();
    }
    let quantile = |pct: u32| -> u8 {
        let mut cumulative: u32 = 0;
        for (d, count) in hist.iter().enumerate().skip(1) {
            cumulative += count;
            if cumulative * 100 >= total * pct {
                return d as u8;
            }
        }
        255
    };
    DeltaDistribution {
        median: quantile(50),
        p90: quantile(90),
        p99: quantile(99),
        changed_pixels: total,
    }
}

/// `count_painted_and_delta` 的返回值：四个旧量 + 差值分布（P-15）。
pub(crate) struct PaintedDelta {
    /// 逐字节不同的像素数（与旧口径一致）。
    pub painted: usize,
    /// 单通道最大差值（与旧口径一致）。
    pub delta_max: u8,
    /// 产出里 alpha 非零的像素数（与旧口径一致）。
    pub footprint: usize,
    /// 落墨像素的 alpha 字节之和（与旧口径一致）。
    pub mass: u64,
    /// 差值分布（新增；同一遍遍历算出）。
    pub distribution: DeltaDistribution,
}

/// **这一笔改了多少个像素** ✓（`medium_stroke` 的 `painted_pixels` ✓；2026-10-16 ✓）。
fn count_painted_and_delta(base: Option<&[u8]>, produced: &[u8]) -> PaintedDelta {
    let mut painted = 0usize;
    let mut delta_max = 0u8;
    let mut footprint = 0usize;
    let mut mass = 0u64;
    let mut hist = [0u32; 256];
    for (index, pixel) in produced.chunks_exact(4).enumerate() {
        if pixel[3] == 0 {
            continue;
        }
        let at = index * 4;
        let before = base.and_then(|pixels| pixels.get(at..at + 4));
        let is_painted = match base {
            Some(_) => before.is_none_or(|old| old != pixel),
            None => pixel.iter().any(|byte| *byte != 0),
        };
        if is_painted {
            painted += 1;
        }
        if pixel[3] != 0 {
            footprint += 1;
            mass += u64::from(pixel[3]);
        }
        let mut pixel_delta: u8 = 0;
        for channel in 0..3 {
            let old = before.map_or(255, |bytes| bytes[channel]);
            let alpha = i32::from(pixel[3]);
            let base_c = i32::from(old);
            let composited = (i32::from(pixel[channel]) * alpha + base_c * (255 - alpha)) / 255;
            let diff = (composited - base_c).unsigned_abs().min(255) as u8;
            delta_max = delta_max.max(diff);
            pixel_delta = pixel_delta.max(diff);
        }
        if pixel_delta > 0 {
            hist[pixel_delta as usize] += 1;
        }
    }
    PaintedDelta {
        painted,
        delta_max,
        footprint,
        mass,
        distribution: delta_distribution(&hist),
    }
}

/// **`export_project`** ✓ —— 一键打成 `.yanshi` 工程包 ✓（真实用户提的缺口 ✓）。
fn write_verify_package(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let path = require_str(args, "path")?;
    let bytes = std::fs::read(&path).map_err(|error| {
        err_detail!(ReferenceNotFound, format!("读不到工程包 {path}：{error}"))
    })?;
    let workspace = &*ctx.workspace;
    let report = crate::verify::verify_package_bytes(&bytes, &|payload| {
        let origin_drawn = match payload.get("origin").and_then(Value::as_str) {
            Some(origin) => origin == "drawn",
            None => payload
                .get("source")
                .and_then(|source| source.get("brush"))
                .and_then(Value::as_str)
                .is_some(),
        };
        origin_drawn
            && payload
                .get("source")
                .is_some_and(|source| brush_source_is_replayable(workspace, source))
    })?;
    Ok(json!({
        "ok": true,
        "path": path,
        "complete": report.complete,
        "referenced": report.referenced,
        "present": report.present,
        "present_and_referenced": report.present_and_referenced,
        "missing_total": report.missing_total,
        "missing_body": report.missing_body,
        "missing_derived": report.missing_derived,
        "omitted": report.omitted,
        "omitted_declared": report.omitted_declared,
        "unparsable_lines": report.unparsable_lines,
        "missing_body_hashes": report.missing_body_hashes,
        "missing_derived_hashes": report.missing_derived_hashes,
        "omitted_hashes": report.omitted_hashes,
        "warnings": report.warnings,
        "stroke_count": report.stroke_count,
        "stroke_reverted_excluded": report.stroke_reverted_excluded,
    }))
}

/// **导入 `.yanshi` 工程包** ✓（与 `export_project` 配对 ✓）。
fn write_import_project(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let path = require_str(args, "path")?;
    let doc_id = optional_str(args, "doc_id");
    if let Some(target) = &doc_id {
        crate::ensure_doc_scope(&ctx.doc_id, ctx.role, target)?;
    }
    let bytes = std::fs::read(&path).map_err(|error| {
        err_detail!(ReferenceNotFound, format!("读不到工程包 {path}：{error}"))
    })?;
    let missing_blob_policy =
        optional_str(args, "missing_blob_policy").unwrap_or_else(|| "error".to_owned());
    let value = ctx.workspace.import_project_with_policy(
        &bytes,
        doc_id.as_deref(),
        &missing_blob_policy,
    )?;
    Ok(value)
}

/// **`delete_document`** ✓ —— 真正删掉一份文档 ✓
fn write_delete_document(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let document_id = require_str(args, "document_id")?;
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &document_id)?;
    ctx.workspace.delete_document(&document_id)
}

/// **`release_document`** —— 把一份文档从内存里放下（与 HTTP 的
fn write_release_document(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let document_id = require_str(args, "document_id")?;
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &document_id)?;
    if !ctx.workspace.document_exists(&document_id) {
        return Err(err_detail!(ReferenceNotFound, format!("文档 {document_id} 不存在（内存里没有、磁盘上也没有），没有什么可放下")));
    }
    let closed = ctx.workspace.close_document(&document_id);
    let persisted = ctx.workspace.document_exists(&document_id);
    Ok(json!({
        "document_id": document_id,
        "closed": closed,
        "persisted": persisted,
        "deleted": false,
        "note": if persisted {
            "已关闭内存中的文档；磁盘上的工作区仍然保留（要真删请用 delete_document）"
        } else {
            "已关闭内存中的文档；工作区没有文件后端，磁盘上没有保留"
        },
    }))
}

/// **`reopen_document`** —— 把一份已落盘的文档重新装进内存（与服务端的
fn write_reopen_document(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let document_id = require_str(args, "document_id")?;
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &document_id)?;
    let was_open = ctx.workspace.document(&document_id).is_some();
    let document = ctx.workspace.open_document(&document_id)?;
    let (width, height) = {
        let state = document.state();
        (state.width, state.height)
    };
    let atoms = document.atom_count();
    let head_seq = document.head_seq();
    Ok(json!({
        "document_id": document_id,
        "opened": true,
        "reopened": !was_open,
        "width": width,
        "height": height,
        "atoms": atoms,
        "head_seq": head_seq,
        "note": if was_open {
            "该文档已在内存里，直接返回，未重复加载"
        } else {
            "已从磁盘原子日志重新装入内存"
        },
    }))
}

/// **`revoke_token`**（审计 H-2）：吊销本文档的一个 capability token ✓。
fn write_revoke_token(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    if ctx.role != crate::token::Role::Owner {
        return Err(err_detail!(PermissionDenied, format!("吊销令牌只允许 owner；当前角色是 {}（editor/viewer 请让 owner 来吊销）", ctx.role.as_str())));
    }
    let raw = require_str(args, "token")?;
    let token = crate::token::CapabilityToken::parse(&raw).map_err(|_| {
        err_detail!(InvalidArgument, "token 形态不对（应为 64 位小写十六进制）")
    })?;
    let (removed, remaining) = ctx.workspace.revoke_token(&ctx.doc_id, &token)?;
    if !removed {
        return Err(err_detail!(ReferenceNotFound, format!("文档 {} 下没有这个令牌（可能已吊销，或它属于别的文档）", ctx.doc_id)));
    }
    Ok(ok_response(json!({
        "revoked": true,
        "doc_id": ctx.doc_id,
        "remaining_tokens": remaining,
    })))
}

/// **`gradient_blend`**（AI 画家需求 P0-1.2）：两点之间**位置与颜色同时插值**，逐笔交给
fn scatter_next(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    ((z >> 11) as f64) / ((1u64 << 53) as f64)
}

/// **`scatter_strokes`**（AI 画家需求 P0-1.3）：区域里随机撒点 ✓，逐笔交给 `write_brush_stroke` ✓
fn write_scatter_strokes(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let brush = require_str(args, "brush")?;
    let seed = args.get("seed").and_then(Value::as_u64).ok_or_else(|| {
        err_detail!(InvalidArgument, "scatter_strokes 必须给 seed（同 seed ⇒ 同结果；不给就没法复现）".to_string())
    })?;
    let count = args
        .get("count")
        .and_then(Value::as_f64)
        .unwrap_or(24.0)
        .clamp(1.0, 2000.0) as usize;
    let area = args.get("area").ok_or_else(|| {
        err_detail!(InvalidArgument, "缺少 area（应为 {x, y, w, h}）".to_string())
    })?;
    let number = |key: &str, default: f64| area.get(key).and_then(Value::as_f64).unwrap_or(default);
    let (ax, ay, aw, ah) = (
        number("x", 0.0),
        number("y", 0.0),
        number("w", 100.0).max(1.0),
        number("h", 100.0).max(1.0),
    );
    let polygon: Vec<(f64, f64)> = args
        .get("area")
        .and_then(|value| value.get("points"))
        .and_then(Value::as_array)
        .map(|points| {
            points
                .iter()
                .filter_map(|point| {
                    let pair = point.as_array()?;
                    Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
                })
                .collect()
        })
        .unwrap_or_default();
    let polygon = if polygon.len() >= 3 {
        Some(polygon)
    } else {
        None
    };
    let (ax, ay, aw, ah) = match &polygon {
        Some(points) => {
            let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
            let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
            let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
            let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
            (
                min_x,
                min_y,
                (max_x - min_x).max(1.0),
                (max_y - min_y).max(1.0),
            )
        }
        None => (ax, ay, aw, ah),
    };
    let palette = args
        .get("palette")
        .and_then(Value::as_array)
        .cloned()
        .filter(|items| !items.is_empty())
        .ok_or_else(|| {
            err_detail!(InvalidArgument, "palette 不能为空（给 [{r,g,b,a} 或 #rrggbb]）".to_string())
        })?;
    let range = |key: &str, low: f64, high: f64| -> (f64, f64) {
        match args.get(key).and_then(Value::as_array) {
            Some(items) if items.len() >= 2 => (
                items[0].as_f64().unwrap_or(low),
                items[1].as_f64().unwrap_or(high),
            ),
            _ => (low, high),
        }
    };
    let (size_low, size_high) = range("size_range", 6.0, 18.0);
    let (opacity_low, opacity_high) = range("opacity_range", 0.4, 1.0);
    let direction = optional_str(args, "direction").unwrap_or_else(|| "random".to_string());
    let clip = optional_str(args, "clip_to_selection").filter(|id| !id.trim().is_empty());
    let fixed_angle = match direction.as_str() {
        "horizontal" => Some(0.0_f64),
        "vertical" => Some(std::f64::consts::FRAC_PI_2),
        "random" => None,
        other => Some(
            other
                .parse::<f64>()
                .map_err(|_| {
                    err_detail!(InvalidArgument, format!("direction 不认识 {other:?} ⇒ 用 horizontal / vertical / random，或 0..360 的角度数字（度）"))
                })?
                .to_radians(),
        ),
    };

    let mut state = seed;
    let mut placed = 0usize;
    let mut skipped_outside = 0usize;
    for _ in 0..count {
        ctx.check_cancelled()?;
        let mut x = ax + scatter_next(&mut state) * aw;
        let mut y = ay + scatter_next(&mut state) * ah;
        if let Some(points) = &polygon {
            let mut tries = 0;
            while tries < 64 && !yanshi_render::geometry::point_in_polygon(x, y, points) {
                x = ax + scatter_next(&mut state) * aw;
                y = ay + scatter_next(&mut state) * ah;
                tries += 1;
            }
            if !yanshi_render::geometry::point_in_polygon(x, y, points) {
                continue;
            }
        }
        let size = size_low + scatter_next(&mut state) * (size_high - size_low).max(0.0);
        let alpha = opacity_low + scatter_next(&mut state) * (opacity_high - opacity_low).max(0.0);
        let angle = fixed_angle.unwrap_or_else(|| scatter_next(&mut state) * std::f64::consts::TAU);
        let pick = palette
            [(scatter_next(&mut state) * palette.len() as f64) as usize % palette.len()]
        .clone();
        let rgb = parse_colour_value(&pick, "palette")?;
        let color = json!({
            "r": rgb[0] as f64,
            "g": rgb[1] as f64,
            "b": rgb[2] as f64,
            "a": ((rgb[3] as f64) * alpha).clamp(0.0, 255.0),
        });
        let length = (size * 1.2).max(4.0);
        let mut stroke = json!({
            "layer_id": layer_id,
            "brush": brush,
            "points": [
                [x.round(), y.round(), 0.5],
                [(x + angle.cos() * length).round(), (y + angle.sin() * length).round(), 0.5],
            ],
            "size": size.round() as i64,
            "color": color,
        });
        if let Some(id) = &clip {
            stroke["clip_to_selection"] = json!(id);
        }
        if let Some(points) = &polygon {
            let half = size / 2.0;
            let (x1, y1) = (x + angle.cos() * length, y + angle.sin() * length);
            let mut inside = true;
            for (px, py) in [
                (x - half, y - half),
                (x + half, y - half),
                (x - half, y + half),
                (x + half, y + half),
                (x1 - half, y1 - half),
                (x1 + half, y1 - half),
                (x1 - half, y1 + half),
                (x1 + half, y1 + half),
            ] {
                if !yanshi_render::geometry::point_in_polygon(px, py, points) {
                    inside = false;
                    break;
                }
            }
            if !inside {
                skipped_outside += 1;
                continue;
            }
        }
        placed += 1;
        write_brush_stroke(ctx, &stroke)?;
    }
    Ok(json!({
        "ok": true,
        "strokes": placed,
        "skipped_outside": skipped_outside,
        "seed": seed,
        "direction": direction,
        "clip_to_selection": clip.clone(),
        "execution": execution_report(ctx),
    }))
}

fn write_gradient_blend(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let brush = require_str(args, "brush")?;
    let size = args.get("size").and_then(Value::as_f64).ok_or_else(|| {
        err_detail!(InvalidArgument, "size 必须是数字（像素）".to_string())
    })?;
    let steps = args
        .get("steps")
        .and_then(Value::as_f64)
        .unwrap_or(64.0)
        .clamp(2.0, 200.0) as usize;
    let smooth = args.get("smooth").and_then(Value::as_bool).unwrap_or(false);

    let point_of = |key: &str| -> Result<(f64, f64, Value)> {
        let value = args.get(key).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("缺少 {key}（应为 {{x, y, color}}）"))
        })?;
        let x = value.get("x").and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("{key}.x 不是数字"))
        })?;
        let y = value.get("y").and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("{key}.y 不是数字"))
        })?;
        let color = value.get("color").cloned().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("{key}.color 缺失"))
        })?;
        Ok((x, y, color))
    };
    let (from_x, from_y, from_color) = point_of("from")?;
    let (to_x, to_y, to_color) = point_of("to")?;

    let rgba_of = |value: &Value, key: &str| -> Result<([f64; 3], f64)> {
        let rgba = yanshi_render::color::parse_spec_color(value).ok_or_else(|| {
            err_detail!(InvalidArgument, yanshi_render::color::color_error(value) .unwrap_or_else(|| format!("{key} 颜色格式非法")))
        })?;
        Ok((
            [
                f64::from(yanshi_render::color::linear_to_byte_exact(rgba[0])),
                f64::from(yanshi_render::color::linear_to_byte_exact(rgba[1])),
                f64::from(yanshi_render::color::linear_to_byte_exact(rgba[2])),
            ],
            f64::from((rgba[3].clamp(0.0, 1.0) * 255.0).round()),
        ))
    };
    let (from_rgb, from_alpha) = rgba_of(&from_color, "from")?;
    let (to_rgb, to_alpha) = rgba_of(&to_color, "to")?;

    let span = ((to_x - from_x).powi(2) + (to_y - from_y).powi(2)).sqrt();
    let (unit_x, unit_y) = if span > 1e-9 {
        ((to_x - from_x) / span, (to_y - from_y) / span)
    } else {
        (1.0, 0.0)
    };
    let gap = (size * 1.5).max(4.0);

    let mut object_ids: Vec<Value> = Vec::new();
    let mut first_stroke = Value::Null;
    let (mut first_color, mut last_color) = (String::new(), String::new());
    for index in 0..steps {
        ctx.check_cancelled()?;
        let t = index as f64 / (steps - 1) as f64;
        let x = from_x + (to_x - from_x) * t;
        let y = from_y + (to_y - from_y) * t;
        let mix = |a: f64, b: f64| (a + (b - a) * t).round().clamp(0.0, 255.0);
        let (r, g, b) = (
            mix(from_rgb[0], to_rgb[0]),
            mix(from_rgb[1], to_rgb[1]),
            mix(from_rgb[2], to_rgb[2]),
        );
        let a = mix(from_alpha, to_alpha);
        let hex = format!("#{:02x}{:02x}{:02x}", r as u8, g as u8, b as u8);
        if index == 0 {
            first_color = hex.clone();
        }
        if index + 1 == steps {
            last_color = hex.clone();
        }
        let stroke = json!({
            "layer_id": layer_id,
            "brush": brush,
            "points": [
                [x.round(), y.round(), 0.5],
                [(x + unit_x * gap).round(), (y + unit_y * gap).round(), 0.5],
            ],
            "size": size.round() as i64,
            "color": {"r": r, "g": g, "b": b, "a": a},
            "smooth": smooth,
        });
        if first_stroke.is_null() {
            first_stroke = stroke.clone();
        }
        let result = write_brush_stroke(ctx, &stroke)?;
        if let Some(id) = result.get("object_id") {
            object_ids.push(id.clone());
        }
    }
    Ok(json!({
        "ok": true,
        "strokes": steps,
        "first_stroke": first_stroke,
        "first_color": first_color,
        "last_color": last_color,
        "object_ids": object_ids,
    }))
}

fn write_gradient_fill(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let from = parse_color_arg(args.get("from"), "from")?;
    let to = parse_color_arg(args.get("to"), "to")?;
    let kind = optional_str(args, "kind").unwrap_or_else(|| "linear".to_string());
    if !matches!(kind.as_str(), "linear" | "radial") {
        return Err(err_detail!(InvalidArgument, format!("未知渐变类型 {kind} ⇒ 可用：linear / radial")));
    }
    let (canvas_width, canvas_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
        .ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("找不到文档 {}", ctx.doc_id))
        })?;
    let (target_x, target_y, width, height) = match args.get("region") {
        Some(value) => {
            let parsed = parse_bbox(value)?;
            let x = (parsed.x.max(0.0) as i32).min(canvas_width as i32);
            let y = (parsed.y.max(0.0) as i32).min(canvas_height as i32);
            let w = (parsed.w.max(1.0) as i32)
                .min(canvas_width as i32 - x)
                .max(1) as usize;
            let h = (parsed.h.max(1.0) as i32)
                .min(canvas_height as i32 - y)
                .max(1) as usize;
            (x, y, w, h)
        }
        None => (0, 0, canvas_width as usize, canvas_height as usize),
    };
    if width == 0 || height == 0 {
        return Err(err_detail!(PreconditionFailed, "文档尺寸是 0 ⇒ 填不了渐变"));
    }

    let angle_degrees = args.get("angle").and_then(Value::as_f64).unwrap_or(0.0);
    let angle_radians = angle_degrees.to_radians();
    let direction = (angle_radians.cos(), angle_radians.sin());
    let corners = [
        (0.0, 0.0),
        (width as f64, 0.0),
        (0.0, height as f64),
        (width as f64, height as f64),
    ];
    let projections: Vec<f64> = corners
        .iter()
        .map(|(x, y)| x * direction.0 + y * direction.1)
        .collect();
    let min_projection = projections.iter().cloned().fold(f64::MAX, f64::min);
    let max_projection = projections.iter().cloned().fold(f64::MIN, f64::max);
    let span = (max_projection - min_projection).max(1e-6);

    let center = match args.get("center") {
        Some(value) => {
            let x = value.get("x").and_then(Value::as_f64).or_else(|| {
                value
                    .as_array()
                    .and_then(|items| items.first())
                    .and_then(Value::as_f64)
            });
            let y = value.get("y").and_then(Value::as_f64).or_else(|| {
                value
                    .as_array()
                    .and_then(|items| items.get(1))
                    .and_then(Value::as_f64)
            });
            match (x, y) {
                (Some(x), Some(y)) => (x - target_x as f64, y - target_y as f64),
                _ => {
                    return Err(err_detail!(InvalidArgument, "center 必须是 {x,y} 或 [x,y]"))
                }
            }
        }
        None => (width as f64 / 2.0, height as f64 / 2.0),
    };
    let radius = args
        .get("radius")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| ((width as f64).powi(2) + (height as f64).powi(2)).sqrt() / 2.0)
        .max(1e-6);

    let mut rgba = vec![0u8; width * height * 4];
    for row in 0..height {
        for column in 0..width {
            let t = if kind == "radial" {
                let dx = column as f64 - center.0;
                let dy = row as f64 - center.1;
                ((dx * dx + dy * dy).sqrt() / radius).clamp(0.0, 1.0)
            } else {
                let projection = column as f64 * direction.0 + row as f64 * direction.1;
                ((projection - min_projection) / span).clamp(0.0, 1.0)
            };
            let at = (row * width + column) * 4;
            for channel in 0..4 {
                let a = from[channel] as f64;
                let b = to[channel] as f64;
                rgba[at + channel] = (a + (b - a) * t).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    let composite = ctx.workspace.store().put(&rgba)?;
    let import_args = json!({
        "layer_id": layer_id,
        "object_id": optional_str(args, "object_id"),
        "bitmap": {
            "blob_hash": composite.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": target_x, "y": target_y, "w": width, "h": height},
    });
    let mut value = write_import_image(ctx, &import_args)?;
    value["kind"] = json!(kind);
    value["angle"] = json!(angle_degrees);
    value["region"] = json!({"x": target_x, "y": target_y, "w": width, "h": height});
    Ok(value)
}

/// **解析 `{r,g,b,a}` 颜色参数** ✓（0..255 ✓；`a` 缺省 255 ✓）。
fn parse_hex_colour(text: &str) -> Option<[u8; 4]> {
    let trimmed = text.trim();
    let body = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let digits: Vec<u8> = body
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<Vec<u8>>>()?;
    match digits.len() {
        3 => Some([digits[0] * 17, digits[1] * 17, digits[2] * 17, 255]),
        4 => Some([
            digits[0] * 17,
            digits[1] * 17,
            digits[2] * 17,
            digits[3] * 17,
        ]),
        6 => Some([
            digits[0] * 16 + digits[1],
            digits[2] * 16 + digits[3],
            digits[4] * 16 + digits[5],
            255,
        ]),
        8 => Some([
            digits[0] * 16 + digits[1],
            digits[2] * 16 + digits[3],
            digits[4] * 16 + digits[5],
            digits[6] * 16 + digits[7],
        ]),
        _ => None,
    }
}

/// **颜色取值的统一入口**（对象或十六进制都认 ✓）—— **认不出来就报错** ✓。
fn parse_colour_value(value: &Value, name: &str) -> Result<[u8; 4]> {
    if let Some(text) = value.as_str() {
        return parse_hex_colour(text).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("{name} 的颜色 {text:?} 解析不了 ⇒ 给 #rgb / #rrggbb / #rrggbbaa 或 {{r,g,b,a}}（0..255）或 {{h,s,l}}（h 用度，s/l 用 0..1）"))
        });
    }
    let object = value.as_object().ok_or_else(|| {
        err_detail!(InvalidArgument, format!("{name} 必须是颜色对象 {{r,g,b,a}}（0..255）/ {{h,s,l}}（h 用度，s/l 用 0..1）或 #rrggbb 这样的字符串"))
    })?;
    if object.contains_key("h") && !object.contains_key("r") {
        let h = object.get("h").and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("{name} 的 h 必须是数字（度，0..360）"))
        })?;
        let frac = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_f64)
                .map(|v| if v > 1.0 { v / 100.0 } else { v })
                .unwrap_or(0.0)
        };
        let [r, g, b] = yanshi_render::color::hsl_to_srgb(h, frac("s"), frac("l"));
        let a = object
            .get("a")
            .and_then(Value::as_u64)
            .unwrap_or(255)
            .min(255) as u8;
        return Ok([r, g, b, a]);
    }
    let mut out = [0u8; 4];
    for (index, key) in ["r", "g", "b", "a"].iter().enumerate() {
        let raw = object.get(*key).and_then(Value::as_u64);
        let fallback = if *key == "a" { 255 } else { 0 };
        out[index] = raw.unwrap_or(fallback).min(255) as u8;
    }
    Ok(out)
}

fn parse_color_arg(value: Option<&Value>, name: &str) -> Result<[u8; 4]> {
    let value = value.ok_or_else(|| {
        err_detail!(InvalidArgument, format!("{name} 缺失 ⇒ 给 #rrggbb 或 {{r,g,b,a}}"))
    })?;
    parse_colour_value(value, name)
}

fn write_texture_background(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let texture = require_str(args, "texture")?;
    let mode = optional_str(args, "mode").unwrap_or_else(|| "tile".to_string());
    if !matches!(mode.as_str(), "tile" | "stretch" | "cover") {
        return Err(err_detail!(InvalidArgument, format!("未知铺法 {mode} ⇒ 可用：tile / stretch / cover")));
    }
    let region = match args.get("region") {
        Some(value) => {
            let parsed = parse_bbox(value)?;
            Some((
                parsed.x.max(0.0) as i32,
                parsed.y.max(0.0) as i32,
                parsed.w.max(1.0) as i32,
                parsed.h.max(1.0) as i32,
            ))
        }
        None => None,
    };
    let (canvas_width, canvas_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
        .ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("找不到文档 {}", ctx.doc_id))
        })?;
    let (target_x, target_y, width, height) = match region {
        Some((rx, ry, rw, rh)) => {
            let x = rx.min(canvas_width as i32).max(0);
            let y = ry.min(canvas_height as i32).max(0);
            let w = rw.min(canvas_width as i32 - x).max(1) as usize;
            let h = rh.min(canvas_height as i32 - y).max(1) as usize;
            (x, y, w, h)
        }
        None => (0, 0, canvas_width as usize, canvas_height as usize),
    };
    if width == 0 || height == 0 || canvas_width == 0 || canvas_height == 0 {
        return Err(err_detail!(PreconditionFailed, "文档尺寸是 0 ⇒ 铺不了背景"));
    }

    let path = ctx.workspace.resolve_asset("texture", &texture)?;
    let bytes = std::fs::read(&path).map_err(|error| {
        err_detail!(ReferenceNotFound, format!("读不到纹理 {}：{error}", path.display()))
    })?;
    let Some((tile_width, tile_height, tile_rgba)) = yanshi_render::png::decode_png(&bytes) else {
        return Err(err_detail!(InvalidArgument, format!("{} 不是能解码的 PNG ⇒ 本项目只解 8 位、非隔行的 RGB/RGBA ✓", path.display())));
    };
    let (tile_width, tile_height) = (tile_width as usize, tile_height as usize);
    if tile_width == 0 || tile_height == 0 {
        return Err(err_detail!(InvalidArgument, format!("{} 的尺寸是 0", path.display())));
    }

    let mut rgba = vec![0u8; width * height * 4];
    match mode.as_str() {
        "stretch" => {
            rgba = yanshi_core::resample::resample_rgba(
                &tile_rgba,
                tile_width as u32,
                tile_height as u32,
                width as u32,
                height as u32,
                yanshi_core::resample::ResampleFilter::Bilinear,
            )
            .ok_or_else(|| {
                err_detail!(PreconditionFailed, "把纹理拉伸到画布尺寸时重采样失败")
            })?;
        }
        "cover" => {
            let scale = (width as f64 / tile_width as f64).max(height as f64 / tile_height as f64);
            let scaled_width = ((tile_width as f64 * scale).round() as usize).max(1);
            let scaled_height = ((tile_height as f64 * scale).round() as usize).max(1);
            let scaled = yanshi_core::resample::resample_rgba(
                &tile_rgba,
                tile_width as u32,
                tile_height as u32,
                scaled_width as u32,
                scaled_height as u32,
                yanshi_core::resample::ResampleFilter::Bilinear,
            )
            .ok_or_else(|| {
                err_detail!(PreconditionFailed, "把纹理等比放大时重采样失败")
            })?;
            let offset_x = (scaled_width.saturating_sub(width)) / 2;
            let offset_y = (scaled_height.saturating_sub(height)) / 2;
            for row in 0..height {
                for column in 0..width {
                    let source_x = (offset_x + column).min(scaled_width - 1);
                    let source_y = (offset_y + row).min(scaled_height - 1);
                    let from = (source_y * scaled_width + source_x) * 4;
                    let to = (row * width + column) * 4;
                    rgba[to..to + 4].copy_from_slice(&scaled[from..from + 4]);
                }
            }
        }
        _ => {
            for row in 0..height {
                for column in 0..width {
                    let document_x = target_x as usize + column;
                    let document_y = target_y as usize + row;
                    let source_x = document_x % tile_width;
                    let source_y = document_y % tile_height;
                    let from = (source_y * tile_width + source_x) * 4;
                    let to = (row * width + column) * 4;
                    rgba[to..to + 4].copy_from_slice(&tile_rgba[from..from + 4]);
                }
            }
        }
    }

    let mut created_layer: Option<String> = None;
    let layer_id = match optional_str(args, "layer_id") {
        Some(given) => given,
        None => {
            let made = write_create_layer(ctx, &json!({ "name": "背景（纹理）" }))?;
            let new_id = made
                .get("layer_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    err_detail!(PreconditionFailed, format!("建背景图层之后没拿到 layer_id：{made}"))
                })?
                .to_string();
            created_layer = Some(new_id.clone());
            let listed = read_list_layers(ctx)?;
            let mut order: Vec<String> = vec![new_id.clone()];
            if let Some(items) = listed.get("layers").and_then(Value::as_array) {
                for item in items {
                    if let Some(id) = item.get("layer_id").and_then(Value::as_str) {
                        if id != new_id {
                            order.push(id.to_string());
                        }
                    }
                }
            }
            if region.is_none() {
                write_reorder_layers(ctx, &json!({ "order": order }))?;
            }
            new_id
        }
    };

    let composite = ctx.workspace.store().put(&rgba)?;
    let import_args = json!({
        "layer_id": layer_id,
        "object_id": optional_str(args, "object_id"),
        "bitmap": {
            "blob_hash": composite.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": target_x, "y": target_y, "w": width, "h": height},
    });
    let layer_had_content = {
        let listed = read_list_layers(ctx)?;
        listed
            .get("layers")
            .and_then(Value::as_array)
            .and_then(|layers| {
                layers.iter().find(|layer| {
                    layer.get("layer_id").and_then(Value::as_str) == Some(layer_id.as_str())
                })
            })
            .and_then(|layer| layer.get("objects").and_then(Value::as_u64))
            .map(|count| count > 0)
            .unwrap_or(false)
    };
    let mut value = write_import_image(ctx, &import_args)?;
    value["texture"] = json!(texture);
    value["mode"] = json!(mode);
    if created_layer.is_none() && layer_had_content {
        value["warning"] = json!(
            "指定的图层里本来就有对象 ⇒ 实测**同层内后导入的位图会压在已有对象之上** \
             ⇒ 想让纹理当背景，请**让它单独占一层**（不传 layer_id 就会自建一层并沉到最底）"
        );
    }
    value["region"] = json!({"x": target_x, "y": target_y, "w": width, "h": height});
    value["is_patch"] = json!(region.is_some());
    value["tile_size"] = json!({"width": tile_width, "height": tile_height});
    if let Some(layer) = created_layer {
        value["created_layer"] = json!(layer);
    }
    Ok(value)
}

/// **一键有机底色 `toned_ground`**（反馈报告 §5.3，功能需求小到中）：
const TONED_GROUND_LAYER_NAME: &str = "底色（笔触）";

/// **确定性伪随机**（splitmix64 ✓）：`seed` 相同 ⇒ 行颜色与抖动逐位相同 ✓ ⇒
fn toned_ground_next(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) as f64 / u64::MAX as f64
}

fn toned_ground_channel(color: &Value, key: &str, required: bool) -> Result<u8> {
    match color.get(key) {
        None => {
            if required {
                Err(err_detail!(InvalidArgument, format!("toned_ground 的 color 缺少 {key} ⇒ 给完整的 {{r,g,b,a}}（0..255 整数；a 可缺省为 255）")))
            } else {
                Ok(255)
            }
        }
        Some(value) => {
            let number = value.as_i64().ok_or_else(|| {
                err_detail!(InvalidArgument, format!("toned_ground 的 color.{key} 必须是 0..255 的整数（给了 {value}）⇒ 小数、字符串、负数、超 255 都不收"))
            })?;
            if !(0..=255).contains(&number) {
                return Err(err_detail!(InvalidArgument, format!("toned_ground 的 color.{key} 越界（{number}）⇒ 只收 0..255，不静默夹紧")));
            }
            Ok(number as u8)
        }
    }
}

fn write_toned_ground(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let color_value = args.get("color").ok_or_else(|| {
        err_detail!(InvalidArgument, "toned_ground 必须给 color（{r,g,b,a}，0..255 整数）⇒ 不给颜色不会静默铺底" .to_string())
    })?;
    if !color_value.is_object() {
        return Err(err_detail!(InvalidArgument, format!("toned_ground 的 color 必须是对象 {{r,g,b,a}}（给了 {color_value}）")));
    }
    let r = toned_ground_channel(color_value, "r", true)?;
    let g = toned_ground_channel(color_value, "g", true)?;
    let b = toned_ground_channel(color_value, "b", true)?;
    let a = toned_ground_channel(color_value, "a", false)?;
    let strength = match args.get("strength") {
        None => 0.5,
        Some(value) => {
            let number = value.as_f64().ok_or_else(|| {
                err_detail!(InvalidArgument, format!("toned_ground 的 strength 必须是数字（给了 {value}）"))
            })?;
            if !number.is_finite() || !(0.0..=1.0).contains(&number) {
                return Err(err_detail!(InvalidArgument, format!("toned_ground 的 strength 必须在 0..1（给了 {number}）⇒ 越界不再静默夹紧")));
            }
            number
        }
    };
    let seed = match args.get("seed") {
        None => 42,
        Some(value) => value.as_u64().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("toned_ground 的 seed 必须是非负整数（给了 {value}）"))
        })?,
    };
    let (canvas_width, canvas_height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
        .ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("找不到文档 {}", ctx.doc_id))
        })?;
    if canvas_width == 0 || canvas_height == 0 {
        return Err(err_detail!(PreconditionFailed, "文档尺寸是 0 ⇒ 铺不了底色".to_string()));
    }
    let listed = read_list_layers(ctx)?;
    let mut replaced = false;
    if let Some(layers) = listed.get("layers").and_then(Value::as_array) {
        let old: Vec<String> = layers
            .iter()
            .filter(|layer| {
                layer.get("name").and_then(Value::as_str) == Some(TONED_GROUND_LAYER_NAME)
            })
            .filter_map(|layer| {
                layer
                    .get("layer_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        for layer_id in old {
            write_delete_layer(ctx, &json!({ "layer_id": layer_id }))?;
            replaced = true;
        }
    }
    let made = write_create_layer(ctx, &json!({ "name": TONED_GROUND_LAYER_NAME }))?;
    let layer_id = made
        .get("layer_id")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            err_detail!(PreconditionFailed, format!("建底色图层之后没拿到 layer_id：{made}"))
        })?
        .to_string();
    let listed = read_list_layers(ctx)?;
    let mut order: Vec<String> = vec![layer_id.clone()];
    if let Some(items) = listed.get("layers").and_then(Value::as_array) {
        for item in items {
            if let Some(id) = item.get("layer_id").and_then(Value::as_str) {
                if id != layer_id {
                    order.push(id.to_string());
                }
            }
        }
    }
    write_reorder_layers(ctx, &json!({ "order": order }))?;
    let min_side = (canvas_width as f64).min(canvas_height as f64);
    let size = (min_side / 6.0).clamp(16.0, 256.0);
    let step = size * 0.30;
    let half = size * 0.25;
    let mut rows: Vec<f64> = Vec::new();
    let mut row_y = size * 0.2;
    while row_y - half < canvas_height as f64 {
        rows.push(row_y);
        row_y += step;
    }
    let mut rng = seed;
    let mut deltas: Vec<[f64; 3]> = rows
        .iter()
        .map(|_| {
            let amp = strength * 32.0;
            [
                (toned_ground_next(&mut rng) * 2.0 - 1.0) * amp,
                (toned_ground_next(&mut rng) * 2.0 - 1.0) * amp,
                (toned_ground_next(&mut rng) * 2.0 - 1.0) * amp,
            ]
        })
        .collect();
    if !deltas.is_empty() {
        let count = deltas.len() as f64;
        for channel in 0..3 {
            let mean = deltas.iter().map(|delta| delta[channel]).sum::<f64>() / count;
            for delta in deltas.iter_mut() {
                delta[channel] -= mean;
            }
        }
    }
    let base = [f64::from(r), f64::from(g), f64::from(b)];
    let mut strokes = 0usize;
    for (index, y) in rows.iter().enumerate() {
        ctx.check_cancelled()?;
        let delta = deltas[index];
        let row_color = json!({
            "r": (base[0] + delta[0]).round().clamp(0.0, 255.0),
            "g": (base[1] + delta[1]).round().clamp(0.0, 255.0),
            "b": (base[2] + delta[2]).round().clamp(0.0, 255.0),
            "a": f64::from(a),
        });
        let point_step = (size * 0.5).max(12.0);
        let mut points: Vec<Value> = Vec::new();
        let mut x = -size / 2.0;
        while x <= canvas_width as f64 + size / 2.0 {
            let jitter = (toned_ground_next(&mut rng) * 2.0 - 1.0) * size * 0.15;
            let pressure = 0.75 + 0.25 * toned_ground_next(&mut rng);
            points.push(json!([
                x.round(),
                (y + jitter).round(),
                (pressure * 100.0).round() / 100.0,
            ]));
            x += point_step;
        }
        write_brush_stroke(
            ctx,
            &json!({
                "layer_id": layer_id,
                "brush": "Classic_Paint",
                "points": points,
                "size": size.round() as i64,
                "color": row_color,
                "label": "toned_ground",
            }),
        )?;
        strokes += 1;
    }
    Ok(json!({
        "ok": true,
        "layer_id": layer_id,
        "created_layer": layer_id,
        "replaced": replaced,
        "brush": "Classic_Paint",
        "color": {"r": r, "g": g, "b": b, "a": a},
        "strength": strength,
        "seed": seed,
        "strokes": strokes,
        "region": {"x": 0, "y": 0, "w": canvas_width, "h": canvas_height},
        "execution": execution_report(ctx),
    }))
}

/// **改已有文档底色 `rebackground`**（反馈报告 §4 单拆项）：
fn rebackground_channel(color: &Value, key: &str, required: bool) -> Result<u8> {
    match color.get(key) {
        None => {
            if required {
                Err(err_detail!(InvalidArgument, format!("rebackground 的 color 缺少 {key} ⇒ 给完整的 {{r,g,b,a}}（0..255 整数；a 可缺省为 255）")))
            } else {
                Ok(255)
            }
        }
        Some(value) => {
            let number = value.as_i64().ok_or_else(|| {
                err_detail!(InvalidArgument, format!("rebackground 的 color.{key} 必须是 0..255 的整数（给了 {value}）⇒ 小数、字符串、负数、超 255 都不收"))
            })?;
            if !(0..=255).contains(&number) {
                return Err(err_detail!(InvalidArgument, format!("rebackground 的 color.{key} 越界（{number}）⇒ 只收 0..255，不静默夹紧")));
            }
            Ok(number as u8)
        }
    }
}

fn write_rebackground(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let previous_background = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开 ⇒ 先建文档或打开已有文档，再改底色", ctx.doc_id))
        })?;
        document.state().background.clone()
    };
    let color_value = args.get("color").ok_or_else(|| {
        err_detail!(InvalidArgument, "rebackground 必须给 color（{r,g,b,a}，0..255 整数）⇒ 不给颜色不会静默改底" .to_string())
    })?;
    if !color_value.is_object() {
        return Err(err_detail!(InvalidArgument, format!("rebackground 的 color 必须是对象 {{r,g,b,a}}（给了 {color_value}）")));
    }
    let r = rebackground_channel(color_value, "r", true)?;
    let g = rebackground_channel(color_value, "g", true)?;
    let b = rebackground_channel(color_value, "b", true)?;
    let a = rebackground_channel(color_value, "a", false)?;
    let background = json!({"r": r, "g": g, "b": b, "a": a});
    let result = ctx.commit(AtomKind::SetBackground, json!({"background": background}))?;
    let mut value = finish_mutation(ctx, &result, None)?;
    value["previous_background"] = previous_background;
    value["background"] = background;
    Ok(value)
}

/// **`save_palette`**（AI 画家需求 P1-5 的写侧）：把 `colors` 规范成 `R G B` ⇒ 写一份临时 `.gpl` ⇒
fn write_save_palette(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let name = require_str(args, "name")?;
    let colors = require_array(args, "colors")?;
    if colors.is_empty() {
        return Err(err_detail!(InvalidArgument, "colors 不能为空".to_string()));
    }
    let channel = |value: &Value, key: &str| value.get(key).and_then(Value::as_f64);
    let mut lines = String::from("GIMP Palette\nName: yanshi\nColumns: 0\n#\n");
    for (index, color) in colors.iter().enumerate() {
        let (r, g, b) = if let (Some(r), Some(g), Some(b)) = (
            channel(color, "r"),
            channel(color, "g"),
            channel(color, "b"),
        ) {
            (r, g, b)
        } else if let Some(text) = color.as_str() {
            let hex = text.trim_start_matches('#');
            if hex.len() != 6 {
                return Err(err_detail!(InvalidArgument, format!("第 {index} 项既不是 {{r,g,b}} 也不是 #rrggbb：{text}")));
            }
            let parse = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16);
            match (parse(0..2), parse(2..4), parse(4..6)) {
                (Ok(r), Ok(g), Ok(b)) => (f64::from(r), f64::from(g), f64::from(b)),
                _ => {
                    return Err(err_detail!(InvalidArgument, format!("第 {index} 项的十六进制读不出来：{text}")))
                }
            }
        } else {
            return Err(err_detail!(InvalidArgument, format!("第 {index} 项既不是 {{r,g,b}} 也不是 #rrggbb")));
        };
        lines.push_str(&format!(
            "{:3} {:3} {:3}\tcolor{}\n",
            r.round().clamp(0.0, 255.0) as u8,
            g.round().clamp(0.0, 255.0) as u8,
            b.round().clamp(0.0, 255.0) as u8,
            index + 1
        ));
    }
    let imported = write_import_asset(
        ctx,
        &json!({
            "kind": "palette",
            "name": name,
            "data_base64": crate::base64::encode(lines.as_bytes()),
            "overwrite": true,
        }),
    )?;
    let listed = write_list_palette_colors(ctx, &json!({"palette": name, "limit": 0}))?;
    Ok(json!({
        "ok": true,
        "name": name,
        "saved": colors.len(),
        "imported": imported,
        "colors": listed.get("colors").cloned().unwrap_or(Value::Null),
    }))
}

fn write_list_palette_colors(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let palette = require_str(args, "palette")?;
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(512) as usize;
    let all = ctx.workspace.palette_colors(&palette)?;
    let total = all.len();
    let take = if limit == 0 { total } else { limit.min(total) };
    let colors: Vec<Value> = all
        .iter()
        .take(take)
        .map(|color| {
            json!({
                "r": color.r, "g": color.g, "b": color.b,
                "hex": format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b),
                "name": color.name,
            })
        })
        .collect();
    Ok(json!({
        "palette": palette,
        "count": colors.len(),
        "total": total,
        "truncated": take < total,
        "hint": if take < total {
            "只返回了前一部分 ⇒ 传 limit: 0 或更大的数可拿到全部"
        } else {
            "这是这个调色板的全部颜色"
        },
        "colors": colors,
    }))
}

/// **笔迹的区域** ✓（落笔前喂底图与落笔后读回像素**共用这一份** ✓）。
fn brush_stroke_region(
    points: &[(f64, f64, f64)],
    size: Option<f64>,
) -> (i32, i32, i32, i32, usize, usize) {
    let mut min_x = f64::MAX;
    let mut min_y = f64::MAX;
    let mut max_x = f64::MIN;
    let mut max_y = f64::MIN;
    for (x, y, _) in points {
        min_x = min_x.min(*x);
        min_y = min_y.min(*y);
        max_x = max_x.max(*x);
        max_y = max_y.max(*y);
    }
    let radius = size.unwrap_or(128.0) / 2.0 + 4.0;
    let x0 = (min_x - radius).floor() as i32;
    let y0 = (min_y - radius).floor() as i32;
    let x1 = (max_x + radius).ceil() as i32;
    let y1 = (max_y + radius).ceil() as i32;
    let width = (x1 - x0).max(1) as usize;
    let height = (y1 - y0).max(1) as usize;
    (x0, y0, x1, y1, width, height)
}

/// **一次 `.myb` 落笔的纯计算结果** ✓（不碰文档 ✓、不提交原子 ✓）。
pub(crate) struct BrushPaint {
    /// 解析后的资产名 ✓（形如 `2B_pencil.myb` ✓）。
    name: String,
    /// 区域左上角 x（文档坐标；预览时即画布坐标 ✓）。
    x0: i32,
    /// 区域左上角 y ✓。
    y0: i32,
    /// 区域宽 ✓。
    width: usize,
    /// 区域高 ✓。
    height: usize,
    /// 区域内的 RGBA8 ✓。
    rgba: Vec<u8>,
    /// 实际调用引擎的步数 ✓。
    steps: usize,
    /// 真正落下的像素数 ✓（0 ⇒ 由 `paint_brush` 统一报错 ✓，不静默 ✓）。
    painted: usize,
    /// **这一笔最多把某个通道改了多少** ✓（0..255 ✓；**∴ 与 `painted` 互补 ✗**）。
    max_delta: u8,
    /// **差值分布** ✓（P-15）：与 `max_delta` 同一遍遍历算出，只统计改了的像素 ✓。
    delta_distribution: DeltaDistribution,
    /// **这一笔是否吃了底图** ✓（第 215 轮 ✓）：等值于
    fed_base: bool,
    /// **短笔触兜底提示**（反馈期 1：3.6a）✓：原路径撑不满一枚 dab 间距时，
    short_stroke_hint: Option<String>,
    /// **这一笔是不是纯橡皮擦除**（Y26-001 路线 B）：`true` ⇒ `rgba` 不是颜色，
    is_erase: bool,
}

/// **时间戳 → 每步秒数**（`parse_brush_point_times` 与重放共用 ✓）——
fn dtimes_from_times(times: &[Option<f64>]) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::with_capacity(times.len());
    let mut previous_ms: Option<f64> = None;
    for time_ms in times {
        let seconds = match (*time_ms, previous_ms) {
            (Some(current), Some(previous)) => ((current - previous) / 1000.0).max(0.0),
            (Some(_), None) => 0.0,
            _ => -1.0,
        };
        if let Some(current) = time_ms {
            previous_ms = Some(*current);
        }
        out.push(seconds);
    }
    out
}

/// **采样点解析** ✓：`[[x,y], [x,y,pressure?], ...]` ✓（`brush_stroke` / `brush_preview` 共用 ✓）。
fn parse_brush_point_times(args: &Value) -> Result<Vec<f64>> {
    let Some(raw) = args.get("points").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let times: Vec<Option<f64>> = raw
        .iter()
        .map(|item| {
            item.as_array()
                .and_then(|pair| pair.get(3))
                .and_then(Value::as_f64)
        })
        .collect();
    Ok(dtimes_from_times(&times))
}

/// **★ 每个点都显式给了压力吗（P1 #11 humanize 的"爆炸半径开关"）★**（第 254 轮）
fn all_points_have_pressure(args: &Value) -> bool {
    match args.get("points").and_then(Value::as_array) {
        Some(items) if !items.is_empty() => items
            .iter()
            .all(|item| item.as_array().and_then(|pair| pair.get(2)).is_some()),
        _ => false,
    }
}

/// **★ 整笔压力"几乎恒定"吗（真机报告 P1：`pressure_curve`）★**（第 254 轮）
fn points_are_flat(points: &[(f64, f64, f64)]) -> bool {
    let Some(first) = points.first() else {
        return true;
    };
    const EPSILON: f64 = 0.06;
    points
        .iter()
        .all(|(_, _, pressure)| (pressure - first.2).abs() <= EPSILON)
}

/// **★ 拟人起收笔包络（需求文档附录二）★**（第 254 轮）
fn apply_humanize_envelope(points: &mut [(f64, f64, f64)]) {
    if points.len() < 2 {
        return;
    }
    let mut arc = vec![0.0_f64; points.len()];
    for i in 1..points.len() {
        let dx = points[i].0 - points[i - 1].0;
        let dy = points[i].1 - points[i - 1].1;
        arc[i] = arc[i - 1] + (dx * dx + dy * dy).sqrt();
    }
    let total = arc[points.len() - 1].max(1e-9);
    for (i, point) in points.iter_mut().enumerate() {
        let t = (arc[i] / total).clamp(0.0, 1.0);
        let head_span = (0.12 * total).clamp(1e-6, 24.0);
        let tail_span = (0.28 * total).clamp(1e-6, 56.0);
        let envelope = if t < 0.12 && arc[i] < head_span {
            ((arc[i] / head_span).powf(0.6)).max(0.12)
        } else if t > 0.72 && (total - arc[i]) < tail_span {
            (((total - arc[i]) / tail_span).powf(1.6)).max(0.06)
        } else {
            1.0
        };
        point.2 = (point.2 * envelope).clamp(0.0, 1.0);
    }
}

/// **★ 退化成"一个点"的笔触自动展开（真机报告 P2 #1）★**（第 254 轮）
fn expand_degenerate_points(
    points: Vec<(f64, f64, f64)>,
    size: Option<f64>,
) -> Vec<(f64, f64, f64)> {
    const EPSILON: f64 = 0.01;
    let Some(first) = points.first().copied() else {
        return points;
    };
    let degenerate = points
        .iter()
        .all(|(x, y, _)| (x - first.0).abs() <= EPSILON && (y - first.1).abs() <= EPSILON);
    if !degenerate || points.len() > 8 {
        return points;
    }
    let reach = size.unwrap_or(24.0).mul_add(0.6, 0.0).max(2.0);
    let pressure = first.2;
    const VERTICES: usize = 8;
    let arc_budget = 3.0 * reach;
    let radius =
        arc_budget / (2.0 * VERTICES as f64 * (std::f64::consts::PI / VERTICES as f64).sin());
    let phase = dot_phase(first.0, first.1);
    (0..VERTICES)
        .map(|i| {
            let angle = phase + (i as f64) * std::f64::consts::TAU / (VERTICES as f64);
            (
                first.0 + radius * angle.cos(),
                first.1 + radius * angle.sin(),
                pressure,
            )
        })
        .chain(std::iter::once({
            let angle = phase;
            (
                first.0 + radius * angle.cos(),
                first.1 + radius * angle.sin(),
                pressure,
            )
        }))
        .collect()
}

/// 退化点的环相位：**只由坐标决定**（⇒ 可重放、可复现 ✓ 与 `path_guide`/`style` 那套确定性纪律一致 ✓）。
fn dot_phase(x: f64, y: f64) -> f64 {
    let mut h = x.to_bits().wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^= y.to_bits().wrapping_add(0x1656_67B1_9E37_79F9);
    h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^= h >> 29;
    (h as f64 / u64::MAX as f64) * std::f64::consts::TAU
}

fn parse_brush_points(args: &Value) -> Result<Vec<(f64, f64, f64)>> {
    brush_points_from_json(args.get("points"))
}

/// **从 JSON 解析控制点** ✓ —— 落笔（`points` ✓）与"改色重跑"（对象上的 `source.points` ✓）
fn brush_points_from_json(value: Option<&Value>) -> Result<Vec<(f64, f64, f64)>> {
    let raw_points = value
        .and_then(Value::as_array)
        .ok_or_else(|| missing("points"))?;
    if raw_points.is_empty() {
        return Err(err_detail!(InvalidArgument, "points 不能为空 ⇒ 至少给一个 [x, y, pressure]"));
    }
    let mut points: Vec<(f64, f64, f64)> = Vec::new();
    for (index, raw) in raw_points.iter().enumerate() {
        let pair = raw.as_array().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("points[{index}] 不是数组 ⇒ 应为 [x, y, pressure]"))
        })?;
        let x = pair.first().and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("points[{index}][0] 不是数字"))
        })?;
        let y = pair.get(1).and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(InvalidArgument, format!("points[{index}][1] 不是数字"))
        })?;
        let pressure_raw = pair.get(2).and_then(Value::as_f64).unwrap_or(0.5);
        if !(0.0..=1.0).contains(&pressure_raw) {
            return Err(err_detail!(InvalidArgument, format!("points[{index}] 的压力必须在 0..1（给了 {pressure_raw}）⇒ 越界不再静默夹紧，请改数字；若想表示「最重」，用 1.0")));
        }
        points.push((x, y, pressure_raw));
    }
    Ok(points)
}

/// **显式 `color_space` 参数的解析**（C1）—— 只认 `"srgb"` / `"linear"` 两个值。
pub(crate) fn parse_color_space_arg(
    args: &Value,
) -> Result<Option<yanshi_render::color::ColorSpace>> {
    color_space_from_value(args.get("color_space"))
}

/// **从一个 JSON 值读 `color_space`**（C1）：`parse_color_space_arg` 的值形态，
pub(crate) fn color_space_from_value(
    value: Option<&Value>,
) -> Result<Option<yanshi_render::color::ColorSpace>> {
    use yanshi_render::color::ColorSpace;
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => match text.as_str() {
            "srgb" => Ok(Some(ColorSpace::Srgb)),
            "linear" => Ok(Some(ColorSpace::Linear)),
            other => Err(err_detail!(InvalidArgument, format!("color_space 只认「srgb」/「linear」（收到「{other}」）⇒ 「srgb」= 0..1 浮点数组按 sRGB 字节解释，「linear」= 浮点数组按线性直通"))),
        },
        Some(other) => Err(err_detail!(InvalidArgument, format!("color_space 必须是字符串「srgb」/「linear」（收到 {other}）"))),
    }
}

/// **对象式颜色落在哪个域** ✓（与 `parse_spec_color` 的对象分支**同一条规则** ✓：
pub(crate) fn object_color_is_byte_domain(map: &serde_json::Map<String, Value>) -> bool {
    map.iter().any(|(key, value)| {
        matches!(key.as_str(), "r" | "g" | "b" | "a")
            && value.as_f64().is_some_and(|number| number > 1.0)
    })
}

/// **颜色输入值实际走了哪个解释空间** ✓（A5 回显 `applied.color_space` ✓；C1 的参数在第 6 块加）。
pub(crate) fn color_space_of(value: &Value) -> &'static str {
    match value {
        Value::String(text) if text.starts_with('#') => "hex",
        Value::Array(items)
            if items
                .iter()
                .any(|item| item.as_f64().is_some_and(|number| number > 1.0)) =>
        {
            "srgb_bytes"
        }
        Value::Array(_) => "linear",
        Value::Object(map) if object_color_is_byte_domain(map) => "srgb_bytes",
        Value::Object(_) => "linear",
        _ => "srgb_bytes",
    }
}

/// **显式 `color_space` 下实际生效的解释空间**（C1 回显）—— 回显词汇与
pub(crate) fn effective_color_space(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> &'static str {
    use yanshi_render::color::ColorSpace;
    match value {
        Value::String(text) if text.starts_with('#') => "hex",
        Value::Object(map) if object_color_is_byte_domain(map) => "srgb_bytes",
        Value::Object(_) => "linear",
        Value::Array(_) => match space {
            Some(ColorSpace::Srgb) => "srgb_bytes",
            Some(ColorSpace::Linear) => "linear",
            None => color_space_of(value),
        },
        _ => "srgb_bytes",
    }
}

/// **报告 5/6 第 6 项：显式 `linear` 下渐变两端混写判据**。
pub(crate) fn mixed_color_space_warning(
    color: Option<&Value>,
    color_to: Option<&Value>,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Option<String> {
    use yanshi_render::color::ColorSpace;
    if !matches!(space, Some(ColorSpace::Linear)) {
        return None;
    }
    let family = |value: &Value| -> Option<&'static str> {
        match value {
            Value::Array(_) => Some("linear"),
            Value::Object(map) if object_color_is_byte_domain(map) => Some("srgb_bytes"),
            Value::Object(_) => Some("linear"),
            Value::String(text) if text.starts_with('#') => Some("srgb_bytes"),
            _ => None,
        }
    };
    let label = |family: &str| -> &'static str {
        if family == "linear" {
            "线性直通"
        } else {
            "sRGB 字节"
        }
    };
    let from = color.filter(|value| !value.is_null()).and_then(family)?;
    let to = color_to.filter(|value| !value.is_null()).and_then(family)?;
    if from == to {
        return None;
    }
    Some(format!(
        "显式 color_space=\"linear\" 下渐变两端混写：color 按{from_label}解释、color_to 按{to_label}解释——显式空间只改数组的解释，字节写法对象式／hex 恒为 sRGB 字节；两端实际按不同空间解码，缺省与像素未改，如需两端同空间请两端用同一写法（都用浮点数组／浮点对象式表线性，或都用字节数组／字节对象式／hex 表 sRGB）",
        from_label = label(from),
        to_label = label(to),
    ))
}

/// **报告 4 P4：未传 `color_space` 且浮点色走了线性直通时的回执 warning 判据**。
pub(crate) fn default_linear_color_warning(
    color: Option<&Value>,
    color_to: Option<&Value>,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Option<String> {
    if space.is_some() {
        return None;
    }
    let walked_linear = [color, color_to]
        .into_iter()
        .flatten()
        .any(|value| value.is_array() && effective_color_space(value, None) == "linear");
    walked_linear.then(|| {
        "未传 color_space：本次颜色按线性直通解释（浮点数组 0..1 直接当线性值），未按 sRGB 解码——同值会比显式传 color_space=\"srgb\" 时更亮；缺省未改，如需 sRGB 解释请显式传 color_space=\"srgb\"".to_owned()
    })
}

/// **本次调用生效参数的回显对象** ✓（A5：只加在 `brush_stroke`／`medium_stroke` 回执 ✓）。
pub(crate) fn applied_echo_values(
    wait_for_render: bool,
    wait_budget_ms: u64,
    preview: bool,
    silent: bool,
    doc_id: &str,
    color: Option<&Value>,
    color_space: Option<yanshi_render::color::ColorSpace>,
) -> Value {
    let mut applied = json!({
        "wait_for_render": wait_for_render,
        "wait_budget_ms": wait_budget_ms,
        "preview": preview,
        "silent": silent,
        "doc_id": doc_id,
    });
    if let Some(color) = color.filter(|value| !value.is_null()) {
        applied["color_space"] = json!(effective_color_space(color, color_space));
    }
    applied
}

/// [`applied_echo_values`] 的调用方形态 ✓：从 `ctx` 与 `args` 取值 ✓。
pub(crate) fn applied_echo(ctx: &ToolContext<'_>, args: &Value) -> Value {
    let space = parse_color_space_arg(args).ok().flatten();
    applied_echo_values(
        ctx.wait_for_render,
        ctx.wait_budget_ms,
        ctx.preview,
        ctx.silent,
        &ctx.doc_id,
        args.get("color"),
        space,
    )
}

/// **色彩写法与其它绘制工具统一** ✓：`{r,g,b,a}`（0..255 ✓）、`[r,g,b,(a)]`（0..1 线性或 0..255 字节 ✓）、
fn brush_color_to_hsv_with_space(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Result<(f32, f32, f32)> {
    let bytes = brush_color_to_srgb_bytes_with_space(value, space)?;
    Ok(yanshi_render::color::rgb_to_hsv(
        bytes[0], bytes[1], bytes[2],
    ))
}

/// **`#RRGGBBAA` 的 alpha 被丢掉时要说出来** ✓（P2-8；期 2 块 2）：
fn hex_alpha_dropped(value: &Value) -> Option<u8> {
    let text = value.as_str()?;
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 8 {
        return None;
    }
    let rgba = yanshi_render::color::parse_hex_color(text)?;
    let alpha = (rgba[3].clamp(0.0, 1.0) * 255.0).round() as u8;
    (alpha < 255).then_some(alpha)
}

/// **颜色 → sRGB 字节（带显式空间）**（C1）：不传空间（`None`）⇒ 与既有量级切换逐字节相同；
fn brush_color_to_srgb_bytes_with_space(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Result<[u8; 3]> {
    let rgba =
        yanshi_render::color::parse_spec_color_with_space(value, space).ok_or_else(|| {
            err_detail!(InvalidArgument, yanshi_render::color::color_error(value) .unwrap_or_else(|| "颜色格式非法".to_owned()))
        })?;
    Ok([
        yanshi_render::color::linear_to_byte_exact(rgba[0]),
        yanshi_render::color::linear_to_byte_exact(rgba[1]),
        yanshi_render::color::linear_to_byte_exact(rgba[2]),
    ])
}

/// **按弧长把路径加密到"够多段"** ✓ —— 一笔多色要沿长度均匀换色 ✓。
fn densify_for_ramp(
    points: &[(f64, f64, f64)],
    step: f64,
    max_points: usize,
) -> Vec<(f64, f64, f64)> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let distance =
        |a: (f64, f64, f64), b: (f64, f64, f64)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let total: f64 = points
        .windows(2)
        .map(|pair| distance(pair[0], pair[1]))
        .sum();
    let count = ((total / step).ceil() as usize).clamp(2, max_points.max(2));
    let mut out = Vec::with_capacity(count);
    out.push(points[0]);
    let mut travelled = 0.0f64;
    let mut target = total / (count - 1) as f64;
    let mut cursor = 1usize;
    let mut segment_start = points[0];
    let mut segment_length = distance(points[0], points[1]);
    while out.len() < count {
        while cursor < points.len() && travelled + segment_length < target {
            travelled += segment_length;
            segment_start = points[cursor];
            cursor += 1;
            if cursor >= points.len() {
                break;
            }
            segment_length = distance(points[cursor - 1], points[cursor]);
        }
        if cursor >= points.len() {
            break;
        }
        let remaining = (target - travelled).max(0.0);
        let t = if segment_length <= f64::EPSILON {
            0.0
        } else {
            (remaining / segment_length).clamp(0.0, 1.0)
        };
        let next = points[cursor];
        out.push((
            segment_start.0 + (next.0 - segment_start.0) * t,
            segment_start.1 + (next.1 - segment_start.1) * t,
            segment_start.2 + (next.2 - segment_start.2) * t,
        ));
        target += total / (count - 1) as f64;
    }
    if out.len() < 2 {
        out.push(points[points.len() - 1]);
    }
    out
}

/// **把控制点按 Catmull-Rom 重采样** ✓ —— 复用**渲染层那一份**插值 ✗（不自己写第二份 ✓）。
fn apply_tremor(points: &[(f64, f64, f64)], amount: f64, seed: u64) -> Vec<(f64, f64, f64)> {
    if amount <= 0.0 || points.len() < 2 {
        return points.to_vec();
    }
    let amount = amount.clamp(0.0, 1.0);
    let lattice = |index: i64| -> f64 {
        let mut x = (index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ seed.wrapping_mul(0xD1B5_4A32_D192_ED03);
        x ^= x >> 30;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 27;
        x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^= x >> 31;
        (x as f64 / u64::MAX as f64) * 2.0 - 1.0
    };
    let noise = |s: f64, lambda: f64| -> f64 {
        let t = s / lambda.max(1e-6);
        let i = t.floor();
        let f = t - i;
        let smooth = 0.5 - 0.5 * (std::f64::consts::PI * f).cos();
        let a = lattice(i as i64);
        let b = lattice(i as i64 + 1);
        a + (b - a) * smooth
    };
    let mut arc = vec![0.0_f64; points.len()];
    for i in 1..points.len() {
        let dx = points[i].0 - points[i - 1].0;
        let dy = points[i].1 - points[i - 1].1;
        arc[i] = arc[i - 1] + (dx * dx + dy * dy).sqrt();
    }
    let mut out = Vec::with_capacity(points.len());
    for (index, point) in points.iter().enumerate() {
        let prev = if index > 0 { points[index - 1] } else { *point };
        let next = if index + 1 < points.len() {
            points[index + 1]
        } else {
            *point
        };
        let (tx, ty) = (next.0 - prev.0, next.1 - prev.1);
        let norm = (tx * tx + ty * ty).sqrt().max(1e-9);
        let (nx, ny) = (-ty / norm, tx / norm);
        let s = arc[index];
        let wrist = noise(s, 90.0);
        let tremor = noise(s, 28.0);
        let offset = amount * (wrist * 1.8 + tremor * 0.7);
        let pressure = (point.2 * (1.0 + 0.03 * wrist * amount)).clamp(0.0, 1.0);
        out.push((point.0 + nx * offset, point.1 + ny * offset, pressure));
    }
    out
}

fn apply_glaze_passes(
    points: &[(f64, f64, f64)],
    passes: usize,
    spacing: f64,
) -> Vec<(f64, f64, f64)> {
    if passes <= 1 || points.len() < 2 || spacing <= 0.0 {
        return points.to_vec();
    }
    let passes = passes.min(8);
    let mut out = Vec::with_capacity(points.len() * passes);
    for (index, point) in points.iter().enumerate() {
        let prev = if index > 0 { points[index - 1] } else { *point };
        let next = if index + 1 < points.len() {
            points[index + 1]
        } else {
            *point
        };
        let (tx, ty) = (next.0 - prev.0, next.1 - prev.1);
        let norm = (tx * tx + ty * ty).sqrt().max(1e-9);
        let (nx, ny) = (-ty / norm, tx / norm);
        for pass in 0..passes {
            let offset = (pass as f64 - (passes as f64 - 1.0) / 2.0) * spacing;
            out.push((point.0 + nx * offset, point.1 + ny * offset, point.2));
        }
    }
    out
}

fn apply_curvature_dwell(points: &[(f64, f64, f64)], strength: f64) -> Vec<(f64, f64, f64)> {
    if strength <= 0.0 || points.len() < 3 {
        return points.to_vec();
    }
    let strength = strength.clamp(0.0, 1.0);
    let mut out: Vec<(f64, f64, f64)> = Vec::with_capacity(points.len() * 2);
    out.push(points[0]);
    for window in points.windows(3) {
        let (a, b, c) = (window[0], window[1], window[2]);
        let (v1x, v1y) = (b.0 - a.0, b.1 - a.1);
        let (v2x, v2y) = (c.0 - b.0, c.1 - b.1);
        let n1 = (v1x * v1x + v1y * v1y).sqrt().max(1e-9);
        let n2 = (v2x * v2x + v2y * v2y).sqrt().max(1e-9);
        let cos = ((v1x * v2x + v1y * v2y) / (n1 * n2)).clamp(-1.0, 1.0);
        let turn = cos.acos();
        let normalized = (turn / std::f64::consts::PI).clamp(0.0, 1.0);
        let extra = (strength * 8.0 * normalized.powf(2.0 / 3.0)).round() as usize;
        out.push(b);
        for step in 1..=extra {
            let t = step as f64 / (extra + 1) as f64;
            out.push((
                b.0 + (c.0 - b.0) * t,
                b.1 + (c.1 - b.1) * t,
                b.2 + (c.2 - b.2) * t,
            ));
        }
    }
    out.push(points[points.len() - 1]);
    out
}

/// **Catmull-Rom 平滑**（把控制点当样条重采样 ⇒ 手写折线不再有硬角）。
pub fn smooth_stroke_points(points: &[(f64, f64, f64)]) -> Vec<(f64, f64, f64)> {
    let points: Vec<yanshi_render::brush::StrokePoint> = points
        .iter()
        .map(|(x, y, pressure)| yanshi_render::brush::StrokePoint {
            x: *x,
            y: *y,
            pressure: *pressure,
        })
        .collect();
    yanshi_render::brush::catmull_rom_smooth(&points, yanshi_render::brush::SMOOTH_SUBDIVISIONS)
        .into_iter()
        .map(|point| (point.x, point.y, point.pressure))
        .collect()
}

/// **★ 大面积预览的点列（新功能问题 6）★**（第 254 轮）
fn area_preview_points(size: f64) -> Vec<(f64, f64, f64)> {
    let length = (size * 5.0).clamp(64.0, 160.0);
    let margin = size + 8.0;
    let amplitude = (size * 0.6).clamp(4.0, 24.0);
    let lanes: i32 = 5;
    let mut points = Vec::with_capacity(lanes as usize * 2);
    for lane in 0..lanes {
        let offset = (lane as f64 / (lanes - 1) as f64 - 0.5) * amplitude * 2.0;
        let y = margin + amplitude + offset;
        let (x0, x1) = if lane % 2 == 0 {
            (margin, margin + length)
        } else {
            (margin + length, margin)
        };
        points.push((x0, y, 0.85));
        points.push((x1, y, 0.85));
    }
    points
}

/// **预览用的固定采样笔迹** ✓ —— 同一支笔刷 ⇒ **逐字节相同**的预览 ✓（判据要用它 ✓）。
fn default_preview_points(size: f64) -> Vec<(f64, f64, f64)> {
    let length = (size * 5.0).clamp(64.0, 160.0);
    let margin = size + 8.0;
    let amplitude = (size * 0.6).clamp(4.0, 24.0);
    let y = margin + amplitude;
    vec![
        (margin, y, 0.35),
        (margin + length * 0.34, y - amplitude * 2.0, 0.9),
        (margin + length * 0.67, y + amplitude * 2.0, 0.5),
        (margin + length, y, 0.35),
    ]
}

/// 一次落笔的**区域** ✓（整数像素边界 ✓）—— 底图 / 读回 / 掩膜三处**必须用同一个** ✗
#[derive(Clone, Copy)]
struct PaintRegion {
    /// 左 ✓。
    x0: i32,
    /// 上 ✓。
    y0: i32,
    /// 右（不含 ✓）。
    x1: i32,
    /// 下（不含 ✓）。
    y1: i32,
    /// 宽 ✓。
    width: usize,
    /// 高 ✓。
    height: usize,
}

impl PaintRegion {
    /// 由 `brush_stroke_region` 的元组构造 ✓（那份公式只写一份 ✓）。
    fn from_bounds(bounds: (i32, i32, i32, i32, usize, usize)) -> Self {
        Self {
            x0: bounds.0,
            y0: bounds.1,
            x1: bounds.2,
            y1: bounds.3,
            width: bounds.4,
            height: bounds.5,
        }
    }

    /// **裁到画布内** ✓ —— 区域与画布取**交集** ✓（画布之外没有像素 ✓）。
    fn clamped(self, canvas_width: u32, canvas_height: u32) -> Self {
        let x0 = self.x0.clamp(0, canvas_width as i32);
        let y0 = self.y0.clamp(0, canvas_height as i32);
        let x1 = self.x1.clamp(0, canvas_width as i32);
        let y1 = self.y1.clamp(0, canvas_height as i32);
        Self {
            x0,
            y0,
            x1,
            y1,
            width: (x1 - x0).max(1) as usize,
            height: (y1 - y0).max(1) as usize,
        }
    }
}

/// 把 surface 里某个区域读成 **RGBA8** ✓（`>> 7` 把 fix15 映回 0..255 ✓），并数出非空像素 ✓。
fn read_surface_region(
    surface: &hokusai::tile_mem::MemSurface,
    region: PaintRegion,
) -> (Vec<u8>, usize) {
    let PaintRegion {
        x0,
        y0,
        x1,
        y1,
        width,
        height,
    } = region;
    let mut rgba = vec![0u8; width * height * 4];
    let mut painted = 0usize;
    for tile_y in (y0.div_euclid(64))..=(y1.div_euclid(64)) {
        for tile_x in (x0.div_euclid(64))..=(x1.div_euclid(64)) {
            let Some(tile) = surface.tile(tile_x, tile_y) else {
                continue;
            };
            for row in 0..64i32 {
                for column in 0..64i32 {
                    let pixel = tile[row as usize][column as usize];
                    let alpha15 = u32::from(pixel[3]);
                    if row == 1 && column == 27 && std::env::var_os("YANSHI_OPEN_TIMING").is_some()
                    {
                        eprintln!("fix15_dump side=server pixel={:?}", pixel);
                    }
                    let straight_byte = |channel: u16| -> u8 {
                        if alpha15 == 0 {
                            return 0;
                        }
                        ((u32::from(channel) * 32767 / alpha15).min(32767) >> 7) as u8
                    };
                    let r = straight_byte(pixel[0]);
                    let g = straight_byte(pixel[1]);
                    let b = straight_byte(pixel[2]);
                    let a = (pixel[3].min(32767) >> 7) as u8;
                    if a == 0 && r == 0 && g == 0 && b == 0 {
                        continue;
                    }
                    let doc_x = tile_x * 64 + column;
                    let doc_y = tile_y * 64 + row;
                    if doc_x < x0 || doc_y < y0 || doc_x >= x1 || doc_y >= y1 {
                        continue;
                    }
                    let at = ((doc_y - y0) as usize * width + (doc_x - x0) as usize) * 4;
                    rgba[at] = r;
                    rgba[at + 1] = g;
                    rgba[at + 2] = b;
                    rgba[at + 3] = a;
                    painted += 1;
                }
            }
        }
    }
    (rgba, painted)
}

/// **★ 落笔 dab 循环的累计纳秒 ✗ ★**（**第 246 轮 ✓；用户裁定「先量笔触占比」✓）
static STAMP_DAB_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// **某设置的求值后值（只计 `brush_radius` 那条映射）**（P-4 跟进：水彩 s36 洗白）。
fn radius_evaluated_value(brush: &hokusai::Brush, setting: hokusai::BrushSetting) -> f64 {
    let sv = brush.get(setting);
    let mut value = f64::from(sv.base_value);
    let radius_log = brush.get(hokusai::BrushSetting::Radius).base_value;
    for mapping in &sv.inputs {
        if mapping.input == hokusai::BrushInput::BrushRadius {
            value += f64::from(mapping.eval(radius_log));
        }
    }
    value
}

#[allow(clippy::too_many_arguments)]
/// **接着上一段继续走** ✓ —— 多色笔迹要逐段换颜色 ✓，但**不能在段边界重新播种** ✗
fn stamp_stroke_from(
    brush: &hokusai::Brush,
    state: &mut hokusai::BrushState,
    surface: &mut hokusai::tile_mem::MemSurface,
    points: &[(f64, f64, f64)],
    previous: &mut Option<(f64, f64, f64)>,
    dtimes: &[f64],
    sensors: BrushSensors,
    skip_smudge: bool,
) -> usize {
    let __t_stamp = std::time::Instant::now();
    let __stamp_probe = std::env::var_os("YANSHI_RENDER_PROBE").is_some();
    const STEP_SECONDS: f64 = 0.01;
    let smudge_amount =
        radius_evaluated_value(brush, hokusai::BrushSetting::Smudge).clamp(0.0, 1.0);
    let smudge_length = radius_evaluated_value(brush, hokusai::BrushSetting::SmudgeLength).max(0.0);
    let stroke_radius = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
    let stroke_radius = if stroke_radius.is_finite() && stroke_radius > 0.0 {
        stroke_radius
    } else {
        0.0
    };
    let drag_length = smudge_length * stroke_radius;
    let smudge_step = smudge_step_amount(smudge_amount, stroke_radius, brush);
    let total_len: f32 = points
        .windows(2)
        .map(|w| {
            let dx = w[1].0 - w[0].0;
            let dy = w[1].1 - w[0].1;
            (dx * dx + dy * dy).sqrt() as f32
        })
        .sum();
    state.stroke_total_length = total_len;
    state.stroke_current_length = 0.0;

    let mut steps = 0usize;
    for (index, (x, y, pressure)) in points.iter().enumerate() {
        let provided = dtimes.get(index).copied().unwrap_or(-1.0);
        let (segment_seconds, distribute) = if provided >= 0.0 {
            (provided, true)
        } else {
            (STEP_SECONDS, false)
        };
        match *previous {
            None => {
                brush.stroke_to(
                    state,
                    surface,
                    *x as f32,
                    *y as f32,
                    *pressure as f32,
                    sensors.xtilt,
                    sensors.ytilt,
                    STEP_SECONDS,
                );
                steps += 1;
            }
            Some((px, py, pp)) => {
                let distance = ((x - px).powi(2) + (y - py).powi(2)).sqrt();
                let divisions = ((distance / 2.0).ceil() as usize).clamp(1, 4096);
                for step in 1..=divisions {
                    let t = step as f64 / divisions as f64;
                    let ix = px + (x - px) * t;
                    let iy = py + (y - py) * t;
                    let ip = pp + (pressure - pp) * t;
                    brush.stroke_to(
                        state,
                        surface,
                        ix as f32,
                        iy as f32,
                        ip as f32,
                        sensors.xtilt,
                        sensors.ytilt,
                        if distribute {
                            segment_seconds / divisions.max(1) as f64
                        } else {
                            STEP_SECONDS
                        },
                    );
                    if smudge_amount > 0.0 && !skip_smudge && drag_length > 0.0 {
                        yanshi_render::brush::smudge_dab(
                            surface,
                            (ix, iy),
                            stroke_radius,
                            (x - px, y - py),
                            drag_length,
                            smudge_step,
                        );
                    }
                    steps += 1;
                }
            }
        }
        *previous = Some((*x, *y, *pressure));
    }
    if __stamp_probe {
        let ms = __t_stamp.elapsed().as_secs_f64() * 1000.0;
        STAMP_DAB_NS.fetch_add(
            __t_stamp.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        eprintln!(
            "PROBE 印章：{ms:.1} ms（{} 枚 dab ✓）｜累计 {:.1} ms",
            steps,
            STAMP_DAB_NS.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6
        );
    }
    steps
}

/// 这支笔刷**会不会读画布** ✓ —— 只有会读的才需要把底图喂进引擎 ✓（其余不喂 ✓，读回里自然只有这笔画下的墨 ✓）。
pub fn myb_text_reads_the_canvas(text: &str) -> bool {
    hokusai::myb::from_str(text)
        .map(|brush| brush_reads_the_canvas(&brush))
        .unwrap_or(false)
}

/// **★ 这支笔刷的压感映射（真机报告 2026-10-15：`pressure_curve` 只对敏感笔刷有效）★**
fn brush_pressure_response(brush: &hokusai::Brush) -> (bool, Vec<&'static str>) {
    let settings: Vec<&'static str> = hokusai::BrushSetting::ALL
        .iter()
        .filter(|setting| {
            brush
                .get(**setting)
                .inputs
                .iter()
                .any(|mapping| mapping.input == hokusai::BrushInput::Pressure)
        })
        .map(|setting| setting.cname())
        .collect();
    (!settings.is_empty(), settings)
}

/// **这支笔刷是不是纯橡皮**（Y26-001 路线 B）：**判定只有这一处** ✗ —— 实现已收拢进
pub use yanshi_render::brush::brush_is_pure_eraser;

/// **这支笔刷会不会读画布** ✓（涂抹 / colorize / posterize / lock_alpha ✓）—— 公开出来，
pub fn brush_reads_the_canvas(brush: &hokusai::Brush) -> bool {
    let smudge_reads = {
        let value = brush.get(hokusai::BrushSetting::Smudge);
        let max_sum: f32 = value
            .inputs
            .iter()
            .map(|mapping| {
                mapping
                    .points
                    .iter()
                    .map(|(_, y)| *y)
                    .reduce(f32::max)
                    .unwrap_or(0.0)
            })
            .sum();
        value.base_value > 0.0 || value.base_value + max_sum > 0.0
    };
    let reads = |setting: hokusai::BrushSetting| {
        let value = brush.get(setting);
        value.base_value > 0.0 || !value.inputs.is_empty()
    };
    smudge_reads
        || reads(hokusai::BrushSetting::Colorize)
        || reads(hokusai::BrushSetting::Posterize)
        || reads(hokusai::BrushSetting::LockAlpha)
        || brush_is_pure_eraser(brush)
}

/// **落墨掩膜** ✓ —— 用**同一支笔刷、同一条路径**在一块**空 surface** 上再走一遍 ✓，
fn prime_stroke_total_length(state: &mut hokusai::BrushState, points: &[(f64, f64, f64)]) {
    state.stroke_total_length = yanshi_core::stroke_length::total_length(points);
}

/// **落笔顶层结论的唯一口径** ✓（A1/B1；`brush_stroke` 与 `medium_stroke` 共用）
pub(crate) fn landed_reason(
    clipped: u64,
    ink_footprint: u64,
    max_delta: u64,
) -> (&'static str, bool) {
    if clipped == 0 {
        ("clipped_empty", false)
    } else if ink_footprint == 0 {
        ("zero_ink", false)
    } else if max_delta == 0 {
        ("invisible_on_background", false)
    } else {
        ("painted", true)
    }
}

/// **纯涂抹笔刷（opaque = 0 ✓）在这里是空的** ✓ —— 那没关系 ✓：
pub(crate) fn origin_of(kind: AtomKind, payload: &Value) -> &'static str {
    if payload
        .get("source")
        .and_then(|source| source.get("brush"))
        .and_then(Value::as_str)
        .is_some()
    {
        "drawn"
    } else if kind == AtomKind::DrawStroke {
        "drawn"
    } else if kind == AtomKind::ImportImage && payload.get("bitmap").is_none() {
        "drawn"
    } else if kind == AtomKind::ImportImage {
        "imported"
    } else if matches!(kind, AtomKind::CreateDocument | AtomKind::CreateLayer) {
        "system"
    } else {
        "generated"
    }
}

pub(crate) fn deposit_nudge(size: f64) -> f64 {
    (size * 0.5).max(4.0)
}

/// **短路径延长**（反馈期 1：3.6a 短笔画单 dab 兜底）。
pub(crate) fn extend_short_path(
    points: &[(f64, f64, f64)],
    trigger: f64,
    target: f64,
) -> Option<Vec<(f64, f64, f64)>> {
    if points.is_empty() || !trigger.is_finite() || !target.is_finite() || target < trigger {
        return None;
    }
    let total_len: f64 = points
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum();
    if !total_len.is_finite() || total_len >= trigger {
        return None;
    }
    let need = target - total_len;
    let (lx, ly, lp) = points[points.len() - 1];
    for w in points.windows(2).rev() {
        let dx = w[1].0 - w[0].0;
        let dy = w[1].1 - w[0].1;
        let d = (dx * dx + dy * dy).sqrt();
        if d > 1e-9 {
            let mut out = points.to_vec();
            out.push((lx + dx / d * need, ly + dy / d * need, lp));
            return Some(out);
        }
    }
    let mut out = points.to_vec();
    out.push((lx + need, ly, lp));
    Some(out)
}

fn brush_deposit_mask(
    brush: &hokusai::Brush,
    size: f64,
    points: &[(f64, f64, f64)],
    region: PaintRegion,
    dtimes: &[f64],
) -> Vec<u8> {
    let mut state = hokusai::BrushState::default();
    prime_stroke_total_length(&mut state, points);
    let mut surface = hokusai::tile_mem::MemSurface::new();
    let owned_points: Vec<(f64, f64, f64)>;
    let points: &[(f64, f64, f64)] =
        match extend_short_path(points, deposit_nudge(size), deposit_nudge(size)) {
            Some(extended) => {
                owned_points = extended;
                &owned_points
            }
            None => points,
        };
    let mut previous: Option<(f64, f64, f64)> = None;
    let _ = stamp_stroke_from(
        brush,
        &mut state,
        &mut surface,
        points,
        &mut previous,
        dtimes,
        BrushSensors::default(),
        true,
    );
    read_surface_region(&surface, region).0
}

/// **解析一支 `.myb` 笔刷** ✓（工作区缓存优先 ✓，与落笔时同一套规则 ✓）。
fn load_brush(workspace: &Workspace, brush_name: &str) -> Result<(String, hokusai::Brush)> {
    let name = if brush_name.ends_with(".myb") {
        brush_name.to_owned()
    } else {
        format!("{brush_name}.myb")
    };
    let path = match workspace.resolve_asset("brush", &name) {
        Ok(path) => path,
        Err(original) => {
            let all = workspace.list_assets("brush").unwrap_or_default();
            let names: Vec<String> = all.iter().map(|entry| entry.name.clone()).collect();
            let lowered = name.to_lowercase();
            if let Some(exact_case) = names
                .iter()
                .find(|candidate| candidate.to_lowercase() == lowered)
            {
                let (found, brush) = load_brush(workspace, exact_case)?;
                return Ok((found, brush));
            }
            let stem = name.trim_end_matches(".myb").to_lowercase();
            let best = names
                .iter()
                .filter_map(|candidate| {
                    let lower = candidate.to_lowercase();
                    let shared = stem
                        .chars()
                        .zip(lower.chars())
                        .take_while(|(a, b)| a == b)
                        .count();
                    let hit = shared >= 3 || (stem.len() >= 3 && lower.contains(&stem));
                    hit.then_some((shared, candidate))
                })
                .max_by_key(|(shared, _)| *shared);
            let hint = match best {
                Some((_, candidate)) => format!("你是不是要找 {candidate}？"),
                None => "可用笔刷名见 list_assets{kind:\"brush\"}".to_owned(),
            };
            let _ = original;
            return Err(err_detail!(ReferenceNotFound, format!("找不到 brush「{name}」⇒ {hint}（名字可省 .myb、大小写不敏感 ✓；共 {} 支）", names.len())));
        }
    };
    let json_text = std::fs::read_to_string(&path).map_err(|error| {
        err_detail!(ReferenceNotFound, format!("读不到笔刷 {}：{error}", path.display()))
    })?;
    let brush: hokusai::Brush = hokusai::myb::from_str(&json_text).map_err(|error| {
        err_detail!(InvalidArgument, format!("{} 不是能解析的 .myb：{error}", path.display()))
    })?;
    Ok((name, brush))
}

/// **一条 `import_image` 的 `source` 是不是"可重放的配方"** ✓ —— 工程包导出用它决定
pub(crate) fn brush_source_is_replayable(workspace: &Workspace, source: &Value) -> bool {
    brush_source_replay_rejection(workspace, source).is_none()
}

/// **一个 `source` 为什么不可重放** ✓（`None` ＝ 可重放 ✓）—— 与
fn brush_source_replay_rejection(workspace: &Workspace, source: &Value) -> Option<&'static str> {
    if source.get("kind").and_then(Value::as_str) != Some("brush") {
        return Some("kind_not_brush");
    }
    let Some(brush) = source.get("brush").and_then(Value::as_str) else {
        return Some("brush_absent");
    };
    match load_brush(workspace, brush) {
        Ok((_, parsed)) => {
            if brush_reads_the_canvas(&parsed) {
                Some("reads_canvas")
            } else {
                None
            }
        }
        Err(_) => Some("brush_unreadable"),
    }
}

/// **从一条净荷里取笔触配方** ✓（P-2 / X-14）：`brush_stroke` 的原子把 `source`
pub(crate) fn payload_brush_source(payload: &Value) -> Option<&Value> {
    payload
        .get("source")
        .filter(|value| !value.is_null())
        .or_else(|| {
            payload
                .get("data")
                .and_then(|data| data.get("source"))
                .filter(|value| !value.is_null())
        })
}

/// **一类 `kept_no_recipe` 的唯一原因** ✓（第 230 轮 ✓，取**第一条不通过的净荷**的拒绝原因 ✓）：
pub(crate) fn payloads_replay_rejection(
    workspace: &Workspace,
    payloads: Option<&Vec<Value>>,
) -> &'static str {
    let Some(payloads) = payloads.filter(|ps| !ps.is_empty()) else {
        return "unreferenced";
    };
    for payload in payloads {
        let Some(source) = payload_brush_source(payload) else {
            return "no_source";
        };
        if let Some(reason) = brush_source_replay_rejection(workspace, source) {
            return reason;
        }
    }
    "all_replayable_but_kept"
}

/// **按记录的 `source` 把一张位图重跑出来** ✓（工程包不带位图时，导入端用它补回来 ✓）。
type ExportResultKey = (String, String, u64, bool, String);
type ExportResultValue = (Vec<u8>, crate::service::ExportStats);
type ExportResultMap = std::collections::HashMap<ExportResultKey, ExportResultValue>;
static EXPORT_RESULT_CACHE: std::sync::OnceLock<std::sync::Mutex<ExportResultMap>> =
    std::sync::OnceLock::new();

/// **一次"试画"的存档**：提交时要原样贴回去（方案 B：存位图）。
struct AttemptRecord {
    doc_id: String,
    layer_id: String,
    brush: String,
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    painted: usize,
    label: Option<String>,
    status: &'static str,
    /// **原始参数**：`based_on` 靠它继承（第 602 轮：这个字段曾加失败，导致四次误判）。
    params: Value,
    /// 创建序号（单调递增）⇒ 淘汰时按它取最旧的 ✓。
    created: u64,
}

type AttemptMap = std::collections::HashMap<String, AttemptRecord>;
static ATTEMPTS: std::sync::OnceLock<std::sync::Mutex<AttemptMap>> = std::sync::OnceLock::new();

fn attempts() -> &'static std::sync::Mutex<AttemptMap> {
    ATTEMPTS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn export_result_cache() -> &'static std::sync::Mutex<ExportResultMap> {
    EXPORT_RESULT_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn export_result_lookup(key: &ExportResultKey) -> Option<ExportResultValue> {
    export_result_cache()
        .lock()
        .ok()
        .and_then(|guard| guard.get(key).cloned())
}

/// 记住本次结果 —— **调用方必须先确认"没有任何 blob 被打包"** ✓（见上面的说明）。
fn export_result_remember(key: ExportResultKey, value: ExportResultValue) {
    if let Ok(mut guard) = export_result_cache().lock() {
        guard.clear();
        guard.insert(key, value);
    }
}

/// 尝试表里**每个文档**最多留这么多条（超出按创建顺序淘汰最旧的）✓。
const MAX_ATTEMPTS_PER_DOC: usize = 100;

/// `log.jsonl` 保留的最大行数：一次尝试最多两行（try + commit/discard）⇒
const MAX_ATTEMPT_LOG_LINES: usize = MAX_ATTEMPTS_PER_DOC * 4;

/// 磁盘上的尝试目录保留 7 天 ✓：跨进程重启仍可查是特性 ✓，但无界堆积会吃满 /tmp ✗。
const ATTEMPT_RETENTION_SECS: u64 = 7 * 24 * 60 * 60;

static ATTEMPT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn next_attempt_seq() -> u64 {
    ATTEMPT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// 尝试落盘的根目录 —— **只此一处** ✓（三处曾各写一遍 ⇒ 改地址时会漏改 ✗）。
fn attempt_root() -> std::path::PathBuf {
    std::env::temp_dir().join("yanshi-attempts")
}

/// 淘汰**该文档**最旧的记录直到不超过 `cap`；返回被淘汰的 id ✓。
fn evict_attempts_over_cap(map: &mut AttemptMap, doc_id: &str, cap: usize) -> Vec<String> {
    let mut mine: Vec<(u64, String)> = map
        .iter()
        .filter(|(_, record)| record.doc_id == doc_id)
        .map(|(id, record)| (record.created, id.clone()))
        .collect();
    if mine.len() <= cap {
        return Vec::new();
    }
    mine.sort_unstable();
    let overflow = mine.len() - cap;
    let mut evicted = Vec::with_capacity(overflow);
    for (_, id) in mine.into_iter().take(overflow) {
        map.remove(&id);
        evicted.push(id);
    }
    evicted
}

/// 每个进程只清一次（`try_stroke` 与 `list_attempts` 共用）✓。
static ATTEMPT_CLEANUP: std::sync::Once = std::sync::Once::new();

/// 启动时清掉**过期**的尝试目录（最后修改早于 7 天）✓。
fn cleanup_stale_attempt_dirs() {
    ATTEMPT_CLEANUP.call_once(|| {
        let removed = cleanup_attempt_dirs_older_than(
            &attempt_root(),
            std::time::Duration::from_secs(ATTEMPT_RETENTION_SECS),
        );
        if removed > 0 {
            eprintln!("偃师：清理了 {removed} 个过期试画目录（超过 7 天）");
        }
    });
}

/// 删掉 `root` 下最新文件修改时间早于 `retention` 的目录；返回删除的个数 ✓。
fn cleanup_attempt_dirs_older_than(
    root: &std::path::Path,
    retention: std::time::Duration,
) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let newest = std::fs::read_dir(&path)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|file| file.metadata().ok()?.modified().ok())
            .max()
            .or_else(|| entry.metadata().ok().and_then(|meta| meta.modified().ok()));
        let stale = newest
            .and_then(|time| now.duration_since(time).ok())
            .is_some_and(|age| age > retention);
        if stale && std::fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 只保留 `log.jsonl` 的最后 `max_lines` 行 ✓（先淘汰旧记录 ✓）。
fn prune_attempt_log(dir: &std::path::Path, max_lines: usize) {
    let path = dir.join("log.jsonl");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return;
    }
    let kept = lines[lines.len() - max_lines..].join("\n");
    let _ = std::fs::write(&path, format!("{kept}\n"));
}

/// **按记录的 `source` 把一笔重跑出来** ✓（export 重放证明与 `update_stroke` 共用 ✓）。
pub(crate) fn replay_brush_paint(ctx: &mut ToolContext<'_>, source: &Value) -> Result<BrushPaint> {
    let brush = source
        .get("brush")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            err_detail!(InvalidArgument, "source 里没有 brush ⇒ 不能重放".to_owned())
        })?
        .to_owned();
    let mut points = brush_points_from_json(source.get("points"))?;
    if source
        .get("smooth")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        points = smooth_stroke_points(&points);
    }
    let color = source.get("color").filter(|value| !value.is_null());
    let color_to = source.get("color_to").filter(|value| !value.is_null());
    let sensors = match source.get("sensors").filter(|value| !value.is_null()) {
        Some(value) => brush_sensors_from_value(value)?,
        None => BrushSensors::default(),
    };
    let color_space = color_space_from_value(source.get("color_space"))?;
    let brush_params = source.get("brush_params").filter(|value| !value.is_null());
    let dtimes: Vec<f64> = match source.get("times") {
        Some(Value::Array(items)) => {
            let times: Vec<Option<f64>> = items.iter().map(|item| item.as_f64()).collect();
            dtimes_from_times(&times)
        }
        _ => Vec::new(),
    };
    let dtimes_ref: &[f64] = &dtimes;
    let color_mixing = match source.get("color_mixing") {
        None | Some(Value::Null) => yanshi_render::color::ColorMixing::Rgb,
        Some(Value::String(name)) => {
            yanshi_render::color::ColorMixing::parse(name).ok_or_else(|| {
                err_detail!(InvalidArgument, format!("source 里的 color_mixing 非法：{name}"))
            })?
        }
        Some(_) => {
            return Err(err_detail!(InvalidArgument, "source 里的 color_mixing 必须是字符串".to_owned()));
        }
    };
    paint_brush(
        ctx,
        &brush,
        &points,
        source.get("size").and_then(Value::as_f64),
        color,
        color_to,
        source.get("opacity").and_then(Value::as_f64),
        source.get("hardness").and_then(Value::as_f64),
        false,
        None,
        brush_params,
        color_mixing,
        dtimes_ref,
        None,
        sensors,
        color_space,
    )
}

pub(crate) fn replay_brush_bitmap(
    workspace: &mut Workspace,
    doc_id: &str,
    source: &Value,
) -> Result<Vec<u8>> {
    let mut ctx = ToolContext::new(workspace, doc_id, "system:replay", "session:replay");
    let paint = replay_brush_paint(&mut ctx, source)?;
    Ok(paint.rgba)
}

/// `brush_params` 子键描述表：`{规范名: 数值}` 里每个键的一句话语义。
const BRUSH_PARAM_GLOSSES: &[(&str, &str)] = &[
    ("opaque", "不透明度（0=透明，1=不透明）"),
    ("opaque_multiply", "不透明度乘数（缺省随压感 0→1）"),
    ("opaque_linearize", "不透明度线性化开关（0/1）"),
    ("radius_logarithmic", "笔尖半径（对数标度）"),
    ("hardness", "硬度（边缘锐度，0=最软，1=最硬）"),
    ("anti_aliasing", "抗锯齿量（0/1 开关）"),
    ("dabs_per_basic_radius", "每单位基础半径的落点数"),
    ("dabs_per_actual_radius", "每单位实际半径的落点数"),
    ("dabs_per_second", "每秒落点数"),
    ("radius_by_random", "半径随机量"),
    ("speed1_slowness", "速度 1 平滑时间"),
    ("speed2_slowness", "速度 2 平滑时间"),
    ("speed1_gamma", "速度 1 响应曲率"),
    ("speed2_gamma", "速度 2 响应曲率"),
    ("speed_ink", "速度出墨量"),
    ("pressure_shape", "压感曲线形态"),
    ("stroke_taper", "笔触收尾渐细量"),
    ("offset_by_random", "随机偏移量"),
    ("offset_by_speed", "速度偏移量"),
    ("offset_by_speed_slowness", "速度偏移平滑时间"),
    ("slow_tracking", "慢速跟随量（落点滞后平滑）"),
    ("slow_tracking_per_dab", "每落点跟随量"),
    ("tracking_noise", "跟随噪声量"),
    ("color_h", "笔尖颜色色相基值"),
    ("color_s", "笔尖颜色饱和度基值"),
    ("color_v", "笔尖颜色明度基值"),
    ("restore_color", "向原色恢复量"),
    ("change_color_h", "颜色色相变化量"),
    ("change_color_l", "颜色亮度变化量"),
    ("change_color_hsl_s", "颜色 HSL 饱和度变化量"),
    ("change_color_v", "颜色明度变化量"),
    ("change_color_hsv_s", "颜色 HSV 饱和度变化量"),
    ("smudge", "涂抹量（抹开已有颜色）"),
    ("smudge_length", "涂抹长度"),
    ("smudge_length_log", "涂抹长度对数"),
    ("smudge_radius_log", "涂抹半径对数"),
    ("eraser", "橡皮擦开关（1=擦除）"),
    ("stroke_threshold", "起笔阈值（低于此压力不出墨）"),
    ("stroke_duration_logarithmic", "笔触持续时间（对数）"),
    ("stroke_holdtime", "按住停留时间"),
    ("custom_input", "自定义输入值"),
    ("custom_input_slowness", "自定义输入平滑时间"),
    ("elliptical_dab_ratio", "椭圆笔尖长短比"),
    ("elliptical_dab_angle", "椭圆笔尖角度（度）"),
    ("direction_filter", "笔尖方向平滑量"),
    ("lock_alpha", "锁定透明通道开关（只改颜色不改 alpha）"),
    ("colorize", "着色量"),
    ("snap_to_pixel", "对齐像素开关"),
    ("pressure_gain_log", "压感增益对数"),
    ("posterize", "海报化开关（色阶量化）"),
    ("posterize_num", "海报化程度"),
    ("paint_mode", "混色模式（0=直接，1=光谱颜料）"),
    ("smudge_transparency", "涂抹透明度量"),
    ("offset_y", "落点 Y 偏移"),
    ("offset_x", "落点 X 偏移"),
    ("offset_angle", "落点偏移方向角"),
    ("offset_angle_asc", "偏移角上升量"),
    ("offset_angle_view", "偏移角视角量"),
    ("offset_angle_2", "第二偏移方向角"),
    ("offset_angle_2_asc", "第二偏移角上升量"),
    ("offset_angle_2_view", "第二偏移角视角量"),
    ("offset_angle_adj", "偏移角调整量"),
    ("offset_multiplier", "偏移倍率"),
    ("gridmap_scale", "网格笔尖缩放"),
    ("gridmap_scale_x", "网格笔尖 X 缩放"),
    ("gridmap_scale_y", "网格笔尖 Y 缩放"),
];

/// 描述表缺失语义行时的占位标记（生产输出里出现它即表示表未同步；判据禁它）。
const BRUSH_PARAM_GLOSS_PENDING: &str = "（语义待补）";

/// 描述表的一行。
pub(crate) struct BrushParamCatalogEntry {
    /// 规范名（`BrushSetting::cname()`）。
    pub cname: &'static str,
    /// 空笔刷实测缺省 `base_value`。
    pub default_base: f32,
    /// 空笔刷里该设置是否另带输入曲线（如 `opaque_multiply` 的 pressure 曲线）。
    pub has_inputs: bool,
    /// 一句话语义；缺失时为占位标记。
    pub gloss: &'static str,
}

/// 生成描述表条目（键集合 = `BrushSetting::ALL`，缺省 = 空笔刷实测值）。
pub(crate) fn brush_params_catalog_entries() -> Vec<BrushParamCatalogEntry> {
    let empty = hokusai::myb::from_str("{}").ok();
    hokusai::BrushSetting::ALL
        .iter()
        .map(|setting| {
            let cname = setting.cname();
            let (default_base, has_inputs) = match &empty {
                Some(brush) => {
                    let value = brush.get(*setting);
                    (value.base_value, !value.inputs.is_empty())
                }
                None => (0.0, false),
            };
            let gloss = BRUSH_PARAM_GLOSSES
                .iter()
                .find(|(name, _)| *name == cname)
                .map(|(_, gloss)| *gloss)
                .unwrap_or(BRUSH_PARAM_GLOSS_PENDING);
            BrushParamCatalogEntry {
                cname,
                default_base,
                has_inputs,
                gloss,
            }
        })
        .collect()
}

/// 描述表渲染文本（接在 `brush_stroke` 的 `brush_params` 描述之后）。
pub(crate) fn brush_params_catalog_text() -> String {
    let entries = brush_params_catalog_entries();
    let mut out = String::new();
    out.push_str(&format!(
        "`brush_params` 子键描述表（{} 项，与 `BrushSetting::ALL` 同步生成）：\n",
        entries.len()
    ));
    out.push_str("- 每个值必须是数值，覆盖该设置的 `base_value`（inputs 动力学曲线不动）。\n");
    out.push_str("- schema 不拦未知键（`additionalProperties: true`），但引擎应用时校验规范名：未知键报 invalid_argument 并给相近名提示。\n");
    out.push_str("- 语义别名组（`hand_jitter` 等，见 `docs/design/brush-params.md`）也接受，展开成真名后按本表计。\n");
    out.push_str("- 缺省列 = 该笔刷 `.myb` 未写该项时生效的 libmypaint 缺省；其余项缺省 0.0。\n");
    for entry in &entries {
        out.push_str(&format!("- `{}`（缺省 {}", entry.cname, entry.default_base));
        if entry.has_inputs {
            out.push_str("，另带输入曲线");
        }
        out.push_str(&format!("）— {}\n", entry.gloss));
    }
    out
}

/// **`.myb` 落笔的唯一实现** ✓ —— 解析笔刷 ✓、按 `size` / `color` 覆盖 ✓、补间 ✓、盖章 ✓、读回 RGBA ✓。
#[allow(clippy::too_many_arguments)]
/// **★ `brush_params`：覆盖 `.myb` 的**任意字段** ✗ ★**（**需求文档 P0 #4 ✓）★
pub const BRUSH_ALIASES: [&str; 4] = [
    "hand_jitter",
    "speed_gain",
    "color_variance",
    "smudge_amount",
];

fn semantic_brush_alias(key: &str) -> Option<&'static [&'static str]> {
    match key {
        "hand_jitter" => Some(&["slow_tracking", "tracking_noise", "offset_by_random"]),
        "speed_gain" => Some(&[
            "speed1_gamma",
            "speed2_gamma",
            "speed1_slowness",
            "speed2_slowness",
        ]),
        "color_variance" => Some(&["change_color_h", "change_color_v", "change_color_hsl_s"]),
        "smudge_amount" => Some(&["smudge", "smudge_length", "smudge_transparency"]),
        _ => None,
    }
}

/// **别名展开的缩放系数** ✓（第 1000+ 轮 ✓）：**∴ 组名**不是"把同一个值复制到 N 个参数"✗** ——
fn alias_scale(group_key: &str, name: &str) -> f32 {
    match (group_key, name) {
        ("color_variance", _) => 0.2,
        _ => 1.0,
    }
}

fn apply_brush_params(brush: &mut hokusai::Brush, params: &Value) -> Result<usize> {
    let object = params.as_object().ok_or_else(|| {
        err_detail!(InvalidArgument, "brush_params 必须是对象：{规范名: 数值}")
    })?;
    let mut applied = 0usize;
    for (key, value) in object {
        let number = value.as_f64().ok_or_else(|| {
            err_detail!(InvalidArgument, format!("brush_params.{key} 必须是数值"))
        })? as f32;
        if let Some(group) = semantic_brush_alias(key) {
            for name in group {
                if let Some(setting) = hokusai::BrushSetting::from_cname(name) {
                    brush.get_mut(setting).base_value = number * alias_scale(key, name);
                    applied += 1;
                }
            }
            continue;
        }
        match hokusai::BrushSetting::ALL.iter().find(|s| s.cname() == key) {
            Some(setting) => {
                brush.get_mut(*setting).base_value = number;
                applied += 1;
            }
            None => {
                let prefix: String = key.chars().take(3).collect();
                let mut hints: Vec<&str> = hokusai::BrushSetting::ALL
                    .iter()
                    .map(|s| s.cname())
                    .filter(|name| !prefix.is_empty() && name.starts_with(&prefix))
                    .take(6)
                    .collect();
                if hints.is_empty() {
                    hints = vec![
                        "smudge",
                        "opaque",
                        "dabs_per_actual_radius",
                        "elliptical_dab_ratio",
                    ];
                }
                return Err(err_detail!(InvalidArgument, format!("brush_params 里没有「{key}」这个规范名（`.myb` 字段名）⇒ 相近的有：{}；完整清单见 list_brushes 的 params", hints.join("、"))));
            }
        }
    }
    Ok(applied)
}

// **★ `#[allow(clippy::too_many_arguments)]` ✗ ★**（**第 254 轮 CI 抓到 ✓）
#[allow(clippy::too_many_arguments)]
fn preview_background(args: &Value) -> Option<[u8; 4]> {
    let value = args.get("background")?;
    let channel = |name: &str, index: usize| -> Option<u8> {
        let raw = value
            .get(name)
            .and_then(Value::as_f64)
            .or_else(|| value.get(index).and_then(Value::as_f64))?;
        let byte = if raw > 1.0 { raw } else { raw * 255.0 };
        Some(byte.round().clamp(0.0, 255.0) as u8)
    };
    Some([
        channel("r", 0)?,
        channel("g", 1)?,
        channel("b", 2)?,
        channel("a", 3).unwrap_or(255),
    ])
}

#[allow(clippy::too_many_arguments)] // 13 个实参：笔刷渲染的完整上下文，拆结构体反而更难读
/// 意图级笔刷参数 → `brush_params` 别名，与显式 `brush_params` 合并（显式优先）。
fn merge_intent_brush_params(args: &Value) -> Result<Option<Value>> {
    const INTENT_ALIASES: [(&str, &str); 2] = [
        ("hand_tremor", "hand_jitter"),
        ("color_breath", "color_variance"),
    ];
    let mut map = Map::new();
    for (intent, alias) in INTENT_ALIASES {
        if let Some(v) = args.get(intent).and_then(Value::as_f64) {
            let v = v.clamp(0.0, 1.0);
            if v > 0.0 {
                map.insert(alias.to_string(), json!(v));
            }
        }
    }
    if let Some(v) = args.get("speed_ink").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            map.insert("speed_ink".to_string(), json!(v));
        }
    }
    if let Some(v) = args.get("pressure_shape").and_then(Value::as_f64) {
        let v = v.clamp(-1.0, 1.0);
        if v != 0.0 {
            map.insert("pressure_shape".to_string(), json!(v));
        }
    }
    if let Some(v) = args.get("stroke_taper").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            map.insert("stroke_taper".to_string(), json!(v));
        }
    }
    if let Some(v) = args.get("dry_brush").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            let dabs = 2.0 - 1.3 * v.powf(1.2);
            map.insert("dabs_per_basic_radius".to_string(), json!(dabs));
            map.insert("dabs_per_actual_radius".to_string(), json!(dabs));
            let size = args
                .get("size")
                .and_then(Value::as_f64)
                .unwrap_or(24.0)
                .max(1.0);
            let radius = size / 2.0;
            let offset = (0.45 * v).max(1.5 / radius);
            let rad_random = (0.55 * v).max(1.0 / radius);
            map.insert("offset_by_random".to_string(), json!(offset));
            map.insert("radius_by_random".to_string(), json!(rad_random));
            map.insert("elliptical_dab_ratio".to_string(), json!(1.0 + 2.5 * v));
            map.insert("opaque_multiply".to_string(), json!(1.0 - 0.55 * v));
        }
    }
    if let Some(v) = args.get("edge_soft").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            let hardness = 0.8 * (1.0 - v);
            map.insert("hardness".to_string(), json!(hardness));
        }
    }
    if let Some(v) = args.get("tilt_shade").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            let ratio = 1.0 + 2.0 * v; // 1.0 → 3.0
            let angle = 45.0 * v; // 0° → 45°
            map.insert("elliptical_dab_ratio".to_string(), json!(ratio));
            map.insert("elliptical_dab_angle".to_string(), json!(angle));
        }
    }
    if let Some(v) = args.get("scatter_texture").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            map.insert("offset_by_random".to_string(), json!(0.8 * v));
            map.insert("radius_by_random".to_string(), json!(0.5 * v));
        }
    }
    if let Some(edge) = args.get("edge") {
        match edge.as_str() {
            Some("hard") => {}
            Some("soft") => {
                let hardness = 0.8 * (1.0 - 0.4);
                map.insert("hardness".to_string(), json!(hardness));
            }
            Some("lost") => {
                map.insert("hardness".to_string(), json!(0.1));
            }
            Some(other) => {
                return Err(err_detail!(InvalidArgument, format!("edge 只接受 hard/soft/lost，得到 \"{other}\"（可用值：hard=硬边、soft=羽化边、lost=消失边）")));
            }
            None => {
                return Err(err_detail!(InvalidArgument, format!("edge 必须是字符串（hard/soft/lost），得到 {}", match edge { Value::Null => "null", Value::Bool(_) => "布尔", Value::Number(_) => "数字", Value::Array(_) => "数组", Value::Object(_) => "对象", _ => "文本", })));
            }
        }
    }
    if let Some(v) = args.get("paint_push").and_then(Value::as_f64) {
        let p = v.clamp(0.0, 1.0);
        if p > 0.0 {
            map.insert("smudge".to_string(), json!(p.powf(0.85) * 0.85));
            map.insert("smudge_length".to_string(), json!(0.35 + 0.55 * p));
            map.insert("smudge_transparency".to_string(), json!(0.0));
        }
    }
    if let Some(obj) = args.get("brush_params").and_then(Value::as_object) {
        for (k, v) in obj {
            map.insert(k.clone(), v.clone());
        }
    }
    if map.is_empty() {
        Ok(None)
    } else {
        Ok(Some(Value::Object(map)))
    }
}

/// 对选区覆盖率做方框模糊（`clip_to_selection` 的 feather 用）。
fn box_blur_coverage(coverage: &mut yanshi_render::geometry::Coverage, radius: u32) {
    let (w, h) = (coverage.width as usize, coverage.height as usize);
    if w == 0 || h == 0 || radius == 0 || coverage.data.len() < w * h {
        return;
    }
    let r = radius as usize;
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let xl = x.saturating_sub(r);
            let xr = (x + r).min(w - 1);
            let mut sum = 0.0f32;
            let mut n = 0usize;
            for xi in xl..=xr {
                sum += coverage.data[y * w + xi];
                n += 1;
            }
            tmp[y * w + x] = sum / n as f32;
        }
    }
    for y in 0..h {
        for x in 0..w {
            let yt = y.saturating_sub(r);
            let yb = (y + r).min(h - 1);
            let mut sum = 0.0f32;
            let mut n = 0usize;
            for yi in yt..=yb {
                sum += tmp[yi * w + x];
                n += 1;
            }
            coverage.data[y * w + x] = sum / n as f32;
        }
    }
}

/// Q4：为 `smart_*` 批量落笔预热裁剪掩膜缓存。
pub fn precompute_clip_mask(
    ctx: &mut ToolContext<'_>,
    selection_id: &str,
) -> Result<std::sync::Arc<PrecomputedClipMask>> {
    if selection_id == "combined" {
        return Err(err_detail!(InvalidArgument, "precompute_clip_mask 暂不支持 combined（走慢路径）".to_owned()));
    }
    let state = document_state(ctx)?;
    let sel_id = if selection_id == "latest" {
        let mut ordered: Vec<(&String, &yanshi_core::Selection)> = state
            .selections
            .iter()
            .filter(|(_, s)| !s.is_deleted())
            .collect();
        ordered.sort_by(|a, b| a.1.created_by.as_str().cmp(b.1.created_by.as_str()));
        ordered.last().map(|(k, _)| (*k).clone()).ok_or_else(|| {
            err_detail!(ReferenceNotFound, "没有可预热的选区".to_owned())
        })?
    } else {
        selection_id.to_owned()
    };
    let sel = state.selections.get(&sel_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("选区 {sel_id} 不存在"))
    })?;

    let (bx, by, bw, bh) = selection_shape_bbox(&sel.shape).unwrap_or((0.0, 0.0, 0.0, 0.0));
    let f = sel.feather.ceil() as i32;
    let x0 = ((bx.floor() as i32) - f).max(0);
    let y0 = ((by.floor() as i32) - f).max(0);
    let x1 = ((bx + bw).ceil() as i32 + f).min(state.width as i32);
    let y1 = ((by + bh).ceil() as i32 + f).min(state.height as i32);
    let w = (x1 - x0).max(0) as u32;
    let h = (y1 - y0).max(0) as u32;
    let mut data = vec![0.0f32; (w * h) as usize];
    if w > 0 && h > 0 {
        if !sel.patches.is_empty() {
            let load_blob = |s: &str| {
                s.parse::<yanshi_core::BlobHash>()
                    .ok()
                    .and_then(|hash| ctx.workspace.store().get(&hash).ok())
            };
            let compiled = yanshi_render::selection::CompiledMask::build(
                sel,
                state.width as i32,
                state.height as i32,
                &load_blob,
            );
            for (i, v) in data.iter_mut().enumerate() {
                *v = compiled.sample(x0 + (i % w as usize) as i32, y0 + (i / w as usize) as i32);
            }
        } else {
            let _ =
                yanshi_render::selection::ensure_bitmap_masks_registered(&[&sel.shape], &|hh| {
                    hh.parse::<yanshi_core::BlobHash>()
                        .ok()
                        .and_then(|hash| ctx.workspace.store().get(&hash).ok())
                });
            let shape = yanshi_render::selection::SelectionShape::from_selection(sel);
            for (i, v) in data.iter_mut().enumerate() {
                let px = x0 as f64 + (i % w as usize) as f64;
                let py = y0 as f64 + (i / w as usize) as f64;
                *v = shape.coverage(px, py);
            }
        }
    }
    let mask = std::sync::Arc::new(PrecomputedClipMask {
        selection_id: sel_id.clone(),
        x0,
        y0,
        width: w,
        height: h,
        data,
    });
    ctx.cached_clip_mask = Some((sel_id, mask.clone()));
    Ok(mask)
}

/// Q4：`smart_*` 生成排线/撒点前的 bbox 早退检查。
pub fn clip_bbox_early_out(
    ctx: &mut ToolContext<'_>,
    clip_id: &str,
    shape_bbox: (f64, f64, f64, f64),
) -> bool {
    if clip_id.is_empty() {
        return false;
    }
    let mask_opt = if let Some((id, m)) = ctx.cached_clip_mask.clone() {
        if id == clip_id {
            Some(m)
        } else {
            None
        }
    } else {
        None
    };
    let mask = match mask_opt {
        Some(m) => m,
        None => match precompute_clip_mask(ctx, clip_id) {
            Ok(m) => m,
            Err(_) => return false,
        },
    };
    let (sx, sy, sw, sh) = shape_bbox;
    let (mx0, my0, mw, mh) = (
        mask.x0 as f64,
        mask.y0 as f64,
        mask.width as f64,
        mask.height as f64,
    );
    sx + sw <= mx0 || mx0 + mw <= sx || sy + sh <= my0 || my0 + mh <= sy
}

/// 解析单个几何对象（外层或孔洞）。`tool` 只用于错误信息。
fn parse_prim_shape(v: &Value, tool: &str) -> Result<PrimShape> {
    if v.get("geometry").is_some() || v.get("bbox").is_some() {
        return Err(err_detail!(InvalidArgument, format!("{tool} 的 `shape` 用的是**平铺**形式：{{\"type\":\"rect\",\"x\":…,\"y\":…,\"w\":…,\"h\":…}} ／ {{\"type\":\"circle\",\"x\":…,\"y\":…,\"r\":…}} ／ {{\"type\":\"polygon\",\"points\":[[x,y],…]}} ✓ （`kind` 可以与 `type` 互换 ✓，但**不要**用 `bbox`／`geometry` ✗），而这次收到的是 `draw_shape.geometry` 那一套 ⇒ **不猜、不兜底成 (0,0,100,100)**（那会擦错地方还回 `ok:true` ✗）")));
    }
    let t = match v
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| v.get("kind").and_then(Value::as_str))
    {
        Some(t) => t,
        None if v.get("d").is_some() || v.get("subpaths").is_some() => "path",
        None => "rect",
    };
    let num = |k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    match t {
        "rect" => Ok(PrimShape::Rect {
            x: num("x"),
            y: num("y"),
            w: v.get("w").and_then(Value::as_f64).unwrap_or(100.0),
            h: v.get("h").and_then(Value::as_f64).unwrap_or(100.0),
        }),
        "circle" => {
            let r = v.get("r").and_then(Value::as_f64).unwrap_or(50.0);
            Ok(PrimShape::Ellipse {
                cx: num("cx"),
                cy: num("cy"),
                rx: r,
                ry: r,
            })
        }
        "ellipse" => {
            if v.get("rx").is_some() || v.get("ry").is_some() {
                Ok(PrimShape::Ellipse {
                    cx: num("cx"),
                    cy: num("cy"),
                    rx: v.get("rx").and_then(Value::as_f64).unwrap_or(50.0),
                    ry: v.get("ry").and_then(Value::as_f64).unwrap_or(50.0),
                })
            } else {
                let w = v.get("w").and_then(Value::as_f64).unwrap_or(100.0);
                let h = v.get("h").and_then(Value::as_f64).unwrap_or(100.0);
                Ok(PrimShape::Ellipse {
                    cx: num("x") + w / 2.0,
                    cy: num("y") + h / 2.0,
                    rx: w / 2.0,
                    ry: h / 2.0,
                })
            }
        }
        "polygon" | "polygon_with_holes" => {
            let points: Vec<(f64, f64)> = v
                .get("points")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|p| {
                            p.as_array().and_then(|pair| {
                                if pair.len() >= 2 {
                                    Some((
                                        pair[0].as_f64().unwrap_or(0.0),
                                        pair[1].as_f64().unwrap_or(0.0),
                                    ))
                                } else {
                                    None
                                }
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(PrimShape::Polygon { points })
        }
        "path" => {
            let invalid = |message: String| {
                err_detail!(InvalidArgument, message)
            };
            let d = v.get("d").and_then(Value::as_str);
            if d.is_some() && v.get("subpaths").is_some() {
                return Err(invalid(format!(
                    "「{tool}」shape 的 d 与 subpaths 只能给一个（二选一）"
                )));
            }
            let wrapper = match d {
                Some(d) => {
                    let subpaths = parse_svg_d(d)
                        .map_err(|reason| invalid(format!("「{tool}」shape 的 d 非法：{reason}")))?;
                    let mut w = serde_json::Map::new();
                    w.insert("subpaths".to_owned(), subpaths);
                    if let Some(rule) = v.get("fill_rule") {
                        w.insert("fill_rule".to_owned(), rule.clone());
                    }
                    Value::Object(w)
                }
                None if v.get("subpaths").is_some() => v.clone(),
                None => {
                    return Err(invalid(format!(
                        "「{tool}」type=path 的 shape 必须给 d（SVG path 字符串）或 subpaths（结构化子路径）之一"
                    )));
                }
            };
            let parsed = yanshi_render::object::parse_path_subpaths(&wrapper)
                .map_err(|reason| invalid(format!("「{tool}」shape 的 path 非法：{reason}")))?;
            Ok(PrimShape::from_path(parsed.subpaths, parsed.fill_rule))
        }
        _ => Err(err_detail!(InvalidArgument, format!("「{tool}」不支持的 shape type：「{t}」（支持 rect/circle/ellipse/polygon/path；path 两种给法：{{\"type\": \"path\", \"d\": \"M 10,10 C 40,0 60,40 90,30 Z\"}} 或只给 {{\"d\": \"M 10,10 C 40,0 60,40 90,30 Z\"}}（缺 type 时按 d/subpaths 特征键认 path），也可给 subpaths 数组）"))),
    }
}

/// 带孔的智能形状：`outer − holes`。
#[derive(Debug, Clone)]
pub struct ParsedSmartShape {
    /// 外层形状。
    pub outer: PrimShape,
    /// 孔洞列表（`outer − holes`）。
    pub holes: Vec<PrimShape>,
    /// 外层的外接盒 `(x0, y0, x1, y1)`（孔洞不扩大 bbox）。
    pub bbox: (f64, f64, f64, f64),
}

impl ParsedSmartShape {
    /// 点是否在有效区域内（外层内且不在任何孔洞内）。
    #[inline]
    pub fn contains(&self, x: f64, y: f64) -> bool {
        self.outer.contains(x, y) && !self.holes.iter().any(|h| h.contains(x, y))
    }

    /// 有效面积 = 外层面积 − 孔洞面积之和（不小于 0）。
    pub fn area(&self) -> f64 {
        let holes_area: f64 = self.holes.iter().map(|h| h.area()).sum();
        (self.outer.area() - holes_area).max(0.0)
    }
}

/// 解析 smart_* 的 `shape` 参数（含可选 `"holes"`）。
pub fn parse_smart_shape(shape: &Value, tool: &str) -> Result<ParsedSmartShape> {
    let outer = parse_prim_shape(shape, tool)?;
    let mut holes = Vec::new();
    if let Some(arr) = shape.get("holes").and_then(Value::as_array) {
        for h in arr {
            if h.as_array().is_some_and(|a| {
                a.first()
                    .is_some_and(|p| p.as_array().is_some_and(|pair| pair.len() >= 2))
            }) {
                let points: Vec<(f64, f64)> = h
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|p| {
                        p.as_array().and_then(|pair| {
                            if pair.len() >= 2 {
                                Some((
                                    pair[0].as_f64().unwrap_or(0.0),
                                    pair[1].as_f64().unwrap_or(0.0),
                                ))
                            } else {
                                None
                            }
                        })
                    })
                    .collect();
                holes.push(PrimShape::Polygon { points });
            } else if h.is_object() {
                holes.push(parse_prim_shape(h, tool)?);
            }
        }
    }
    let bbox = outer.bbox();
    Ok(ParsedSmartShape { outer, holes, bbox })
}

/// smart_* 共享：方向场（③ 方向场的基础设施）。
#[derive(Debug, Clone)]
pub enum DirectionField {
    /// 全场恒定角度（度）。
    Constant(f64),
    /// `[[x,y,angle_deg],...]` 的带软核单位向量反距离加权插值。
    Guides {
        /// 引导点 `(x, y, angle_deg)`。
        points: Vec<(f64, f64, f64)>,
        /// 软核半径平方。
        eps_sq: f64,
    },
    /// 降采样网格上的逐格角度（`direction_from` 产物）。
    Grid {
        /// 网格覆盖的文档区域 `(x0, y0, x1, y1)`。
        bbox: (f64, f64, f64, f64),
        /// 网格宽。
        w: usize,
        /// 网格高。
        h: usize,
        /// 行主序角度（度）。
        angles: Vec<f32>,
    },
}

impl DirectionField {
    /// 全场恒定角度（度）。
    pub fn constant(deg: f64) -> Self {
        DirectionField::Constant(deg)
    }

    /// 从 `direction_guides` 参数构造。`bbox` 用于计算软核半径。
    pub fn from_guides(v: &Value, bbox: (f64, f64, f64, f64)) -> Option<Self> {
        let arr = v.as_array()?;
        let mut points = Vec::new();
        for g in arr {
            let g = g.as_array()?;
            if g.len() < 3 {
                continue;
            }
            points.push((
                g[0].as_f64().unwrap_or(0.0),
                g[1].as_f64().unwrap_or(0.0),
                g[2].as_f64().unwrap_or(0.0),
            ));
        }
        if points.is_empty() {
            return None;
        }
        let (bx0, by0, bx1, by1) = bbox;
        let max_side = (bx1 - bx0).max(by1 - by0).max(1.0);
        let eps = 0.08 * max_side;
        Some(DirectionField::Guides {
            points,
            eps_sq: eps * eps,
        })
    }

    /// 任意点 (x,y) 处的方向角（度）。Guides 用单位向量 IDW（p=2），
    pub fn angle_at(&self, x: f64, y: f64) -> f64 {
        match self {
            DirectionField::Constant(deg) => *deg,
            DirectionField::Guides { points, eps_sq } => {
                let mut vx = 0.0;
                let mut vy = 0.0;
                for (gx, gy, deg) in points {
                    let rad = deg.to_radians();
                    let dx = x - gx;
                    let dy = y - gy;
                    let w = 1.0 / (dx * dx + dy * dy + eps_sq);
                    vx += w * rad.cos();
                    vy += w * rad.sin();
                }
                if vx.abs() < 1e-12 && vy.abs() < 1e-12 {
                    points[0].2
                } else {
                    vy.atan2(vx).to_degrees()
                }
            }
            DirectionField::Grid { bbox, w, h, angles } => {
                let (bx0, by0, bx1, by1) = *bbox;
                if *w == 0 || *h == 0 || angles.is_empty() {
                    return 0.0;
                }
                let fx =
                    ((x - bx0) / (bx1 - bx0).max(1e-9) * *w as f64).clamp(0.0, (*w - 1) as f64);
                let fy =
                    ((y - by0) / (by1 - by0).max(1e-9) * *h as f64).clamp(0.0, (*h - 1) as f64);
                let ix = fx.round() as usize;
                let iy = fy.round() as usize;
                angles[iy * *w + ix] as f64
            }
        }
    }
}

/// 从 `direction_from` 构造方向场网格：
pub fn direction_field_from_coverage(
    coverage: &dyn Fn(f64, f64) -> f64,
    bbox: (f64, f64, f64, f64),
    mode: &str,
) -> DirectionField {
    let (bx0, by0, bx1, by1) = bbox;
    let bw = (bx1 - bx0).max(1.0);
    let bh = (by1 - by0).max(1.0);
    let scale = (bw.max(bh) / 4.0 / 256.0).clamp(0.25, 1.0);
    let gw = ((bw * scale).round() as usize).clamp(4, 256);
    let gh = ((bh * scale).round() as usize).clamp(4, 256);
    let mut grid = vec![0.0f64; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            let x = bx0 + (gx as f64 + 0.5) / gw as f64 * bw;
            let y = by0 + (gy as f64 + 0.5) / gh as f64 * bh;
            grid[gy * gw + gx] = coverage(x, y).clamp(0.0, 1.0);
        }
    }
    let r = ((gw.min(gh) as f64 / 10.0).round() as usize).clamp(1, 6);
    for _ in 0..3 {
        grid = box_blur_1d(&grid, gw, gh, r, true);
        grid = box_blur_1d(&grid, gw, gh, r, false);
    }
    let mut angles = vec![0.0f32; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            let at = |x: isize, y: isize| -> f64 {
                let cx = x.clamp(0, gw as isize - 1) as usize;
                let cy = y.clamp(0, gh as isize - 1) as usize;
                grid[cy * gw + cx]
            };
            let gx_ = gx as isize;
            let gy_ = gy as isize;
            let dx = (at(gx_ + 1, gy_ - 1) + 2.0 * at(gx_ + 1, gy_) + at(gx_ + 1, gy_ + 1))
                - (at(gx_ - 1, gy_ - 1) + 2.0 * at(gx_ - 1, gy_) + at(gx_ - 1, gy_ + 1));
            let dy = (at(gx_ - 1, gy_ + 1) + 2.0 * at(gx_, gy_ + 1) + at(gx_ + 1, gy_ + 1))
                - (at(gx_ - 1, gy_ - 1) + 2.0 * at(gx_, gy_ - 1) + at(gx_ + 1, gy_ - 1));
            let ang = if mode == "shape_contour" {
                dx.atan2(-dy)
            } else {
                dy.atan2(dx)
            };
            angles[gy * gw + gx] = ang.to_degrees() as f32;
        }
    }
    DirectionField::Grid {
        bbox,
        w: gw,
        h: gh,
        angles,
    }
}

/// 一维盒式模糊（`direction_field_from_coverage` 用）。`horizontal` 控制方向。
fn box_blur_1d(grid: &[f64], w: usize, h: usize, r: usize, horizontal: bool) -> Vec<f64> {
    let mut out = vec![0.0; w * h];
    if horizontal {
        for y in 0..h {
            for x in 0..w {
                let lo = x.saturating_sub(r);
                let hi = (x + r).min(w - 1);
                let mut s = 0.0;
                for k in lo..=hi {
                    s += grid[y * w + k];
                }
                out[y * w + x] = s / (hi - lo + 1) as f64;
            }
        }
    } else {
        for x in 0..w {
            for y in 0..h {
                let lo = y.saturating_sub(r);
                let hi = (y + r).min(h - 1);
                let mut s = 0.0;
                for k in lo..=hi {
                    s += grid[k * w + x];
                }
                out[y * w + x] = s / (hi - lo + 1) as f64;
            }
        }
    }
    out
}

/// 从 smart_* 的 `args` 解析方向场参数。
pub fn parse_direction_field(
    args: &Value,
    parsed: &ParsedSmartShape,
    fallback_deg: f64,
) -> (DirectionField, Option<f64>) {
    let bbox = parsed.bbox;
    if let Some(g) = args.get("direction_guides") {
        if let Some(field) = DirectionField::from_guides(g, bbox) {
            let mut vx = 0.0;
            let mut vy = 0.0;
            if let DirectionField::Guides { points, .. } = &field {
                for (_, _, deg) in points {
                    let rad = deg.to_radians();
                    vx += rad.cos();
                    vy += rad.sin();
                }
            }
            let mean = if vx.abs() < 1e-12 && vy.abs() < 1e-12 {
                None
            } else {
                Some(vy.atan2(vx).to_degrees())
            };
            return (field, mean);
        }
    }
    if let Some(mode) = args.get("direction_from").and_then(Value::as_str) {
        if matches!(mode, "shape_contour" | "shape_normal" | "mask_gradient") {
            let parsed_clone = parsed.clone();
            let field = direction_field_from_coverage(
                &move |x, y| {
                    if parsed_clone.contains(x, y) {
                        1.0
                    } else {
                        0.0
                    }
                },
                bbox,
                mode,
            );
            return (field, None);
        }
    }
    (DirectionField::Constant(fallback_deg), None)
}

/// 构造 Q1 变换矩阵：`M = T(translate) ∘ T(pivot) ∘ R(rotate) ∘ S(scale) ∘ T(-pivot)`。
fn selection_affine(dx: f64, dy: f64, sx: f64, sy: f64, theta: f64, px: f64, py: f64) -> Affine2x3 {
    let (cos_t, sin_t) = (theta.cos(), theta.sin());
    [
        cos_t * sx,
        -sin_t * sy,
        -cos_t * sx * px + sin_t * sy * py + px + dx,
        sin_t * sx,
        cos_t * sy,
        -sin_t * sx * px - cos_t * sy * py + py + dy,
    ]
}

/// 2x3 仿射矩阵求逆（Q1 位图选区逆向重采样用）。退化矩阵返回 `None`。
fn invert_affine(m: &Affine2x3) -> Option<Affine2x3> {
    let [a, b, c, d, e, f] = *m;
    let det = a * e - b * d;
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    Some([
        e * inv,
        -b * inv,
        (b * f - e * c) * inv,
        -d * inv,
        a * inv,
        (d * c - a * f) * inv,
    ])
}

/// 双线性插值采样 u8 网格（Q1 位图选区逆向重采样）。越界按 0 处理
fn bilinear_sample_u8_zero_fill(grid: &[u8], w: usize, h: usize, x: f64, y: f64) -> u8 {
    let x0 = x.floor() as i64;
    let y0 = y.floor() as i64;
    let fx = x - x0 as f64;
    let fy = y - y0 as f64;
    let get = |ix: i64, iy: i64| -> f64 {
        if ix < 0 || iy < 0 || ix >= w as i64 || iy >= h as i64 {
            0.0
        } else {
            grid[iy as usize * w + ix as usize] as f64
        }
    };
    let v = get(x0, y0) * (1.0 - fx) * (1.0 - fy)
        + get(x0 + 1, y0) * fx * (1.0 - fy)
        + get(x0, y0 + 1) * (1.0 - fx) * fy
        + get(x0 + 1, y0 + 1) * fx * fy;
    v.round().clamp(0.0, 255.0) as u8
}

/// 从选区 shape JSON 提取包围盒 `(x, y, w, h)`（Q1：算 pivot 缺省值与变换后 bbox 用）。
fn selection_shape_bbox(shape: &Value) -> Option<(f64, f64, f64, f64)> {
    let kind = shape
        .get("kind")
        .or_else(|| shape.get("type"))
        .and_then(Value::as_str)?;
    match kind {
        "rect" | "ellipse" | "circle" => {
            let src = shape.get("bbox").filter(|v| v.is_object()).unwrap_or(shape);
            let num = |k: &str| src.get(k).and_then(Value::as_f64);
            if let (Some(x), Some(y), Some(w), Some(h)) = (
                num("x"),
                num("y"),
                num("w").or_else(|| num("width")),
                num("h").or_else(|| num("height")),
            ) {
                return Some((x, y, w, h));
            }
            if let (Some(cx), Some(cy), Some(rx), Some(ry)) = (
                shape.get("cx").and_then(Value::as_f64),
                shape.get("cy").and_then(Value::as_f64),
                shape.get("rx").and_then(Value::as_f64),
                shape.get("ry").and_then(Value::as_f64),
            ) {
                return Some((cx - rx, cy - ry, rx * 2.0, ry * 2.0));
            }
            None
        }
        "polygon" | "lasso" => {
            let points = shape.get("points")?.as_array()?;
            let (mut ax, mut ay) = (f64::INFINITY, f64::INFINITY);
            let (mut bx, mut by) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            for p in points {
                let arr = p.as_array()?;
                let x = arr.first()?.as_f64()?;
                let y = arr.get(1)?.as_f64()?;
                ax = ax.min(x);
                ay = ay.min(y);
                bx = bx.max(x);
                by = by.max(y);
            }
            if ax.is_finite() && bx.is_finite() {
                Some((ax, ay, bx - ax, by - ay))
            } else {
                None
            }
        }
        "path" => {
            let parsed = yanshi_render::object::parse_path_subpaths(shape).ok()?;
            yanshi_render::object::path_control_bbox(&parsed.subpaths)
        }
        "bitmap" => {
            let arr = shape.get("bbox")?.as_array()?;
            let n = |i: usize| arr.get(i).and_then(Value::as_f64).unwrap_or(0.0);
            Some((n(0), n(1), n(2), n(3)))
        }
        _ => None,
    }
}

/// 从 shape JSON 提取多边形顶点（Q1 旋转变换用）。rect 返回 4 角点。
fn selection_shape_points(shape: &Value, bbox: (f64, f64, f64, f64)) -> Option<Vec<(f64, f64)>> {
    let kind = shape
        .get("kind")
        .or_else(|| shape.get("type"))
        .and_then(Value::as_str)?;
    match kind {
        "polygon" | "lasso" => {
            let points = shape.get("points")?.as_array()?;
            let mut out = Vec::with_capacity(points.len());
            for p in points {
                let arr = p.as_array()?;
                out.push((arr.first()?.as_f64()?, arr.get(1)?.as_f64()?));
            }
            if out.len() >= 3 {
                Some(out)
            } else {
                None
            }
        }
        "rect" => {
            let (x, y, w, h) = bbox;
            Some(vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)])
        }
        "ellipse" | "circle" => {
            let (x, y, w, h) = bbox;
            let (cx, cy, rx, ry) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
            Some(
                (0..64)
                    .map(|i| {
                        let a = i as f64 * std::f64::consts::TAU / 64.0;
                        (cx + rx * a.cos(), cy + ry * a.sin())
                    })
                    .collect(),
            )
        }
        _ => None,
    }
}

/// **笔刷预览** ✓ —— 用**同一支笔刷真画一小笔** ✓，回一张小 PNG ✓。
fn write_brush_preview(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let preview_explicit_max_px = explicit_max_px(args)?;
    let preview_wants_image = wants_return_image(args);
    let preview_max_px = preview_explicit_max_px.or_else(|| {
        if optional_bool(args, "return_image").unwrap_or(false) {
            Some(RETURN_IMAGE_DEFAULT_MAX_PX)
        } else {
            None
        }
    });
    let brush_name = require_str(args, "brush")?;
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(24.0);
    if size <= 0.0 {
        return Err(err_detail!(InvalidArgument, "size 必须大于 0"));
    }
    if size > 512.0 {
        return Err(err_detail!(InvalidArgument, format!("预览的 size 上限是 512 ✓（要给的是 {size}）—— 预览是「看这支笔长什么样」✓，出图请用 brush_stroke + export_png ✓")));
    }
    let points = match args.get("points") {
        Some(value) if !value.is_null() => parse_brush_points(args)?,
        _ => default_preview_points(size),
    };
    let points = if optional_bool(args, "smooth").unwrap_or(false) {
        smooth_stroke_points(&points)
    } else {
        points
    };
    let paint = paint_brush(
        ctx,
        &brush_name,
        &points,
        Some(size),
        args.get("color"),
        args.get("color_to"),
        args.get("opacity").and_then(Value::as_f64),
        args.get("hardness").and_then(Value::as_f64),
        optional_bool(args, "read_canvas").unwrap_or(false),
        None,
        args.get("brush_params"),
        yanshi_render::color::ColorMixing::Rgb,
        &[],
        preview_background(args),
        BrushSensors::default(),
        parse_color_space_arg(args)?,
    )?;
    let (width, height) = (paint.width as u32, paint.height as u32);
    let png = yanshi_render::png::encode_png(width, height, &paint.rgba).ok_or_else(|| {
        err_detail!(ResourceExhausted, format!("预览尺寸 {width}×{height} 超出 PNG 编码能力"))
    })?;
    let bytes = png.len();
    let hash = ctx.workspace.store().put(&png)?.to_string();
    let ink_footprint = paint.rgba.chunks_exact(4).filter(|px| px[3] != 0).count();
    let delta_regime = if paint.fed_base {
        "canvas_base"
    } else {
        "document_background_base"
    };
    let mut value = json!({
        "ok": true,
        "brush": paint.name,
        "width": width,
        "height": height,
        "painted_pixels": paint.painted,
        "ink_footprint_pixels": ink_footprint,
        "ink_pixels": ink_footprint,
        "delta_regime": delta_regime,
        "max_channel_delta": paint.max_delta,
        "delta_median": paint.delta_distribution.median,
        "delta_p90": paint.delta_distribution.p90,
        "delta_p99": paint.delta_distribution.p99,
        "changed_pixels": paint.delta_distribution.changed_pixels,
        "steps": paint.steps,
        "blob_hash": hash,
        "thumb_url": format!("yanshi://blob/{hash}"),
        "mime_type": "image/png",
        "bytes": bytes,
    });
    if optional_bool(args, "read_canvas").unwrap_or(false) {
        value["read_canvas"] = json!(true);
        value["read_canvas_effective"] = json!(false);
        if args.get("background").is_some_and(|v| !v.is_null()) {
            value["background_applied"] = json!(false);
            value["background_note"] = json!("`background` 被 `read_canvas` 覆盖：读画布会用文档的可见像素，
所以传进来的纯色底不会出现在预览里（两个参数互斥，`read_canvas` 优先）。要纯色底就别传 `read_canvas`。");
        }
        value["read_canvas_note"] =
            json!("read_canvas 只改变了笔刷是否走『读画布』那条路（会读画布的笔因此输出不同）；**底图内容仍未读入** ⇒ 预览里的底**仍是**空白**（渲染层未提交，见 brush-capability-gap 第一百七十八节）。所以『读数与画上去一致』**仍未达成**。");
    }
    value["target_layer_supported"] = json!(false);
    value["target_layer_note"] = json!("预览不支持只读某一层（没有 layer_id 参数）：`render_region_raw` 读的是文档合成。要做这种预览，需要渲染层提供按层读取；这与「底图内容仍未读入」是同一处限制。要只看一层，用 export_png 的 layer_id（它走文档合成，能按层导出）。");
    if let Some(hint) = paint.short_stroke_hint {
        value["warnings"] = json!([hint]);
    }
    value["color_space"] = json!("srgb");
    value["color_space_note"] = json!("`brush_preview` 恒在 **sRGB 字节空间**混色（`ColorMixing::Rgb` 直接对 u8 插值；`Pigment` 也以 `ks_to_srgb` 结束）⇒ **不是 linear**。所以 `max_channel_delta` 这类差值也在 sRGB 里量；若你的参考图或计算在 linear/LAB/HSV 里，**Δ 不能直接比**。输入色的解释空间另见 `applied.color_space`（`color_space` 参数：`srgb`/`linear`，不传 ⇒ 量级切换；只改输入解释，不改混色与输出）。");
    value["applied"] = applied_echo(ctx, args);
    if let Some(raw_path) = optional_str(args, "output_path") {
        let target = guarded_output_path(&raw_path)?;
        let overwritten = target.exists();
        std::fs::write(&target, &png).map_err(|error| {
            err_detail!(InvalidArgument, format!("写文件失败：{} ⇒ {error}", target.display()))
        })?;
        value["image_file"] = json!({
            "path": target.display().to_string(),
            "bytes": bytes,
            "width": width,
            "height": height,
            "mime_type": "image/png",
            "overwritten": overwritten,
        });
    } else if preview_wants_image {
        match preview_max_px {
            Some(cap) => match encode_image_capped(&paint.rgba, width, height, cap) {
                Some((capped, capped_w, capped_h, scaled)) => {
                    value["image"] = json!({
                        "mime_type": "image/png",
                        "data": base64::encode(&capped),
                        "width": capped_w,
                        "height": capped_h,
                    });
                    if scaled {
                        value["scaled_from"] = json!([width, height]);
                        value["scaled_note"] = json!(format!(
                            "预览 {}×{} 超过 max_px={}，已自动缩小到 {}×{} 内嵌；要看原尺寸请传 max_px={}",
                            width,
                            height,
                            cap,
                            capped_w,
                            capped_h,
                            width.max(height)
                        ));
                    }
                }
                None => {
                    value["image_omitted"] = json!(true);
                    value["image_omitted_reason"] = json!("预览图缩放或编码失败，未内嵌 base64");
                }
            },
            None => {
                value["image"] = json!({
                    "mime_type": "image/png",
                    "data": base64::encode(&png),
                    "width": width,
                    "height": height,
                });
            }
        }
    }
    Ok(value)
}

/// **★ `swatch_brush_strokes`：试笔触（P0 #6 · 需求文档附录五）★**
fn write_swatch_brush_strokes(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let swatch_explicit_max_px = explicit_max_px(args)?;
    let swatch_max_px = swatch_explicit_max_px.or_else(|| {
        if optional_bool(args, "return_image").unwrap_or(false) {
            Some(RETURN_IMAGE_DEFAULT_MAX_PX)
        } else {
            None
        }
    });
    let names = |key: &str| -> Vec<Value> {
        match args.get(key) {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::String(one)) => vec![Value::String(one.clone())],
            _ => Vec::new(),
        }
    };
    let brushes = names("brushes");
    let colors = names("colors");
    if brushes.is_empty() {
        return Err(err_detail!(InvalidArgument, "brushes 不能为空（给一个字符串数组，如 [\"Blender\",\"blending\"]）"));
    }
    let colors = if colors.is_empty() {
        vec![Value::Null]
    } else {
        colors
    };
    let mut paths: Vec<Option<Value>> = match args.get("paths") {
        Some(Value::Array(items)) if !items.is_empty() => items.iter().cloned().map(Some).collect(),
        _ => vec![None],
    };
    if paths.is_empty() {
        paths = vec![None];
    }
    let area_preview = matches!(
        args.get("preview_size")
            .and_then(Value::as_str)
            .unwrap_or("single"),
        "area" | "patch" | "large"
    );
    let output_dir = match optional_str(args, "output_path") {
        Some(raw) => {
            let dir = guarded_output_path(&raw)?;
            std::fs::create_dir_all(&dir).map_err(|error| {
                err_detail!(PreconditionFailed, format!("建不了输出目录 {}：{error}", dir.display()))
            })?;
            Some(dir)
        }
        None => None,
    };
    let mut swatches: Vec<Value> = Vec::new();
    for brush in &brushes {
        for color in &colors {
            for (path_index, path) in paths.iter().enumerate() {
                let mut sub = serde_json::Map::new();
                sub.insert("brush".to_owned(), brush.clone());
                if let Some(size) = args.get("size") {
                    sub.insert("size".to_owned(), size.clone());
                }
                if !color.is_null() {
                    sub.insert("color".to_owned(), color.clone());
                }
                if let Some(points) = path {
                    sub.insert("points".to_owned(), points.clone());
                } else if area_preview {
                    let preview_size = args.get("size").and_then(Value::as_f64).unwrap_or(24.0);
                    sub.insert(
                        "points".to_owned(),
                        json!(area_preview_points(preview_size)
                            .into_iter()
                            .map(|(x, y, pressure)| json!([x, y, pressure]))
                            .collect::<Vec<_>>()),
                    );
                }
                if let Some(smooth) = args.get("smooth") {
                    sub.insert("smooth".to_owned(), smooth.clone());
                }
                if let Some(params) = args.get("brush_params") {
                    sub.insert("brush_params".to_owned(), params.clone());
                }
                for key in [
                    "background",
                    "read_canvas",
                    "opacity",
                    "hardness",
                    "color_to",
                ] {
                    if let Some(value) = args.get(key) {
                        sub.insert(key.to_owned(), value.clone());
                    }
                }
                let wants_image = wants_return_image(args);
                let wants_file = output_dir.is_some();
                let image_allowed = (wants_image || wants_file) && swatches.len() < 8;
                if image_allowed {
                    if let Some(dir) = &output_dir {
                        let file = dir.join(format!("swatch_{}.png", swatches.len()));
                        sub.insert(
                            "output_path".to_owned(),
                            Value::String(file.display().to_string()),
                        );
                    } else {
                        sub.insert("include_image".to_owned(), Value::Bool(true));
                        if let Some(cap) = swatch_max_px {
                            sub.insert("max_px".to_owned(), json!(cap));
                        }
                    }
                }
                match write_brush_preview(ctx, &Value::Object(sub)) {
                    Ok(rendered) => swatches.push(json!({
                        "brush": brush,
                        "color": color,
                        "path_index": path_index,
                        "ok": true,
                        "painted_pixels": rendered.get("painted_pixels").cloned().unwrap_or(Value::Null),
                        "ink_footprint_pixels": rendered
                            .get("ink_footprint_pixels")
                            .cloned()
                            .unwrap_or(Value::Null),
                        "ink_pixels": rendered.get("ink_pixels").cloned().unwrap_or(Value::Null),
                        "delta_regime": rendered.get("delta_regime").cloned().unwrap_or(Value::Null),
                        "max_channel_delta": rendered
                            .get("max_channel_delta")
                            .cloned()
                            .unwrap_or(Value::Null),
                        "thumb_url": rendered.get("thumb_url").cloned().unwrap_or(Value::Null),
                        "mime_type": rendered.get("mime_type").cloned().unwrap_or(Value::Null),
                        "image": rendered.get("image").cloned().unwrap_or(Value::Null),
                        "image_file": rendered.get("image_file").cloned().unwrap_or(Value::Null),
                        "image_skipped": if (wants_image || wants_file) && !image_allowed {
                            json!("超过 8 张上限，用 thumb_url 取图")
                        } else {
                            Value::Null
                        },
                    })),
                    Err(error) => swatches.push(json!({
                        "brush": brush,
                        "color": color,
                        "path_index": path_index,
                        "ok": false,
                        "error": format!("{error}"),
                    })),
                }
            }
        }
    }
    let count = swatches.len();
    let skipped_reasons: Vec<&Value> = swatches
        .iter()
        .filter_map(|entry| entry.get("image_skipped"))
        .filter(|reason| !reason.is_null())
        .collect();
    let ok_n = swatches
        .iter()
        .filter(|s| s.get("ok") == Some(&Value::Bool(true)))
        .count();
    Ok(json!({
        "ok": ok_n == count,
        "all_ok": ok_n == count,
        "swatches": swatches,
        "count": count,
        "ok_count": ok_n,
        "fail_count": count - ok_n,
        "image_skipped_count": skipped_reasons.len(),
        "image_skipped": if skipped_reasons.is_empty() {
            Value::Null
        } else {
            json!(skipped_reasons)
        },
        "note": "试笔触：不写文档、不生成 atom（可放心试）。满意之后用同一组参数调 brush_stroke 真画；两者共用同一条落笔实现。"
    }))
}
fn write_list_assets(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let kind = require_str(args, "kind")?;
    let entries = ctx.workspace.list_assets(&kind)?;
    let mut items = asset_entries_to_json(&entries);
    if kind == "brush" {
        for item in items.iter_mut() {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_lowercase();
            let mut tags: Vec<&str> = Vec::new();
            for (tag, needles) in BRUSH_TAG_HINTS {
                if needles.iter().any(|needle| name.contains(needle)) {
                    tags.push(tag);
                }
            }
            if let Some(object) = item.as_object_mut() {
                object.insert("tags".to_owned(), json!(tags));
            }
        }
    }
    if let Some(wanted) = optional_str(args, "tag") {
        let wanted = wanted.to_lowercase();
        items.retain(|item| {
            item.get("tags")
                .and_then(Value::as_array)
                .map(|tags| tags.iter().any(|tag| tag.as_str() == Some(wanted.as_str())))
                .unwrap_or(false)
        });
    }
    let can_import = ctx.workspace.asset_dir(&kind).is_ok();
    Ok(json!({
        "kind": kind,
        "count": items.len(),
        "tag_source": if kind == "brush" { json!("name") } else { Value::Null },
        "can_import": can_import,
        "hint": if !can_import {
            "纯内存模式 ⇒ 只能看到内置资产；要导入或抓取，请给服务器 --root（工作区目录）"
        } else if items.is_empty() {
            "这一类还没有资产 ⇒ 用 import_asset 导入，或跑 scripts/fetch-textures.sh 抓 CC0 纹理"
        } else {
            "source=bundled 随发行包发布；source=cache 是本地导入/抓取的（同名时后者生效）"
        },
        "assets": items,
    }))
}

/// **名字 → 用途标签**的启发式表 ✓（报告第 5 条 ✓：让"199 支笔刷"可按用途筛 ✓）。
const BRUSH_TAG_HINTS: &[(&str, &[&str])] = &[
    ("fur", &["fur", "hair", "bristle", "pelt"]),
    ("feather", &["feather", "plume", "wing"]),
    ("ink", &["ink", "sumi", "pen", "caligraph"]),
    ("pencil", &["pencil", "graphite", "charcoal", "crayon"]),
    (
        "paint",
        &[
            "paint",
            "oil",
            "acrylic",
            "gouache",
            "watercolor",
            "watercolour",
        ],
    ),
    ("marker", &["marker", "felt", "chisel", "brushpen"]),
    (
        "texture",
        &[
            "texture", "grain", "noise", "paper", "canvas", "sponge", "splatter",
        ],
    ),
    ("airbrush", &["airbrush", "spray", "soft", "blur", "smoke"]),
    (
        "pattern",
        &["pattern", "stamp", "star", "dot", "hatch", "line"],
    ),
    ("eraser", &["eras", "wipe", "clean"]),
];

/// **导入一件资产** ✓ —— 用户明确要求"**Web 与 MCP 都要能导入**" ✓。
fn write_import_asset(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let kind = require_str(args, "kind")?;
    let name = require_str(args, "name")?;
    let overwrite = args
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut given: Vec<&str> = Vec::new();
    if optional_str(args, "path").is_some() {
        given.push("path");
    }
    if args.get("blob").is_some_and(|value| !value.is_null()) {
        given.push("blob");
    }
    if args.get("data_base64").and_then(Value::as_str).is_some() {
        given.push("data_base64");
    }
    crate::file_source::check_exclusive(&given)?;
    let bytes = if let Some(path) = optional_str(args, "path") {
        if let Some(scheme) = crate::file_source::url_scheme(&path) {
            return Err(YanshiError::new(
                ErrorCode::InvalidArgument,
                ErrorContext::detail(format!(
                    "path 的 scheme 不支持：{scheme}://（本地文件请直接给路径，不要用 file://）"
                )),
            ));
        }
        let (bytes, _resolved) = crate::file_source::resolve_local_path(
            &path,
            ctx.workspace.root_path(),
            crate::file_source::max_upload_bytes(),
        )?;
        bytes
    } else if let Some(blob) = args.get("blob") {
        let hash_text = blob
            .get("blob_hash")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err_detail!(InvalidArgument, "blob 里缺少 blob_hash ⇒ 形如 {blob_hash,size,mime_type}")
            })?;
        let hash: yanshi_core::BlobHash = hash_text.parse().map_err(|_| {
            err_detail!(InvalidArgument, format!("blob_hash 不合法：{hash_text}"))
        })?;
        ctx.workspace.store().get(&hash)?
    } else if let Some(bytes) = crate::file_source::decode_base64_param(
        args,
        "data_base64",
        crate::file_source::max_upload_bytes(),
    )? {
        bytes
    } else {
        return Err(missing("path、blob 或 data_base64"));
    };
    let written = ctx
        .workspace
        .import_asset(&kind, &name, &bytes, overwrite)?;
    Ok(json!({
        "ok": true,
        "kind": kind,
        "name": name,
        "bytes": bytes.len(),
        "path": written.display().to_string(),
        "hint": "已进工作区缓存 ⇒ list_assets 立刻能看到；它不进 git ✓，也不会随发行包发布 ✓",
    }))
}

/// **资产列表转 JSON** ✓（三类共用 ✓ ⇒ 三处不会各变一样 ✗）。
fn asset_entries_to_json(entries: &[crate::service::TextureEntry]) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| {
            let extension = entry
                .name
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase())
                .unwrap_or_default();
            json!({
                "name": entry.name,
                "bytes": entry.bytes,
                "source": entry.source,
                "format": extension,
                "category": asset_category(&entry.name),
                "usable": entry.usable,
            })
        })
        .collect()
}

/// **资产分类** ✓ —— 就是文件名前缀 ✓（不另造一套分类 ✗）：`classic-` / `deevad-` / `ramon-` /
fn asset_category(name: &str) -> &'static str {
    for category in ["classic", "deevad", "ramon", "brushkit"] {
        if name.starts_with(category) {
            return match category {
                "classic" => "classic",
                "deevad" => "deevad",
                "ramon" => "ramon",
                _ => "brushkit",
            };
        }
    }
    "其他"
}

fn write_list_textures(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let dir = optional_str(args, "dir");
    let entries = ctx.workspace.list_textures(dir.as_deref())?;
    let items = asset_entries_to_json(&entries);
    Ok(json!({
        "dir": dir.unwrap_or_else(|| "textures".to_string()),
        "count": items.len(),
        "hint": if items.is_empty() {
            "没有可用纹理 ⇒ 跑 scripts/fetch-textures.sh --root <工作区> 抓取 CC0 纹理（默认来自 ambientCG ✓）"
        } else {
            "usable=true 的才能直接导入（内核解 PNG/JPEG ✓）；source=bundled 随发行包发布，source=cache 是本地抓的"
        },
        "textures": items,
    }))
}

/// **客户端给的输出路径必须落在允许目录内** —— 第三方代码审计的 P0 第 1 条：
fn normalize_lexically(path: &std::path::Path) -> std::path::PathBuf {
    let mut out = std::path::PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push(std::path::Component::RootDir);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// 规则：只接受**相对**路径 ✓；拒绝任何 `..` 组件 ✓；相对**导出目录**解析
fn guarded_output_path(raw: &str) -> Result<std::path::PathBuf> {
    let candidate = std::path::Path::new(raw);
    let root = std::env::var("YANSHI_EXPORT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from("exports"));
    let normalized = normalize_lexically(candidate);
    if let Err(error) = std::fs::create_dir_all(&root) {
        return Err(err_detail!(PreconditionFailed, format!("导出目录 {} 建不出来 ⇒ {error}（可用 YANSHI_EXPORT_DIR 指定一个可写目录）", root.display())));
    }
    if normalized.is_absolute() {
        let normalized_root = normalize_lexically(&root);
        let normalized_temp = normalize_lexically(&std::env::temp_dir());
        let inside =
            normalized.starts_with(&normalized_root) || normalized.starts_with(&normalized_temp);
        if !inside {
            let absolute_root = std::path::absolute(&normalized_root)
                .map(|path| normalize_lexically(&path))
                .unwrap_or_else(|_| normalized_root.clone());
            return Err(err_detail!(PreconditionFailed, format!("拒绝写 {raw}：只能写进导出目录（缺省 ./exports，可用 YANSHI_EXPORT_DIR 改）或系统临时目录；当前导出目录：{}", absolute_root.display())));
        }
        return Ok(normalized);
    }
    if candidate
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(err_detail!(PreconditionFailed, format!("拒绝写 {raw}：路径里不许出现 ..（导出目录内的相对路径才行）")));
    }
    Ok(root.join(candidate.strip_prefix("exports").unwrap_or(candidate)))
}

/// **导出失败删目标文件**（P2-12 的 RAII 守卫）。
pub(crate) struct DeleteTargetOnFailure {
    path: Option<std::path::PathBuf>,
}

impl DeleteTargetOnFailure {
    pub(crate) fn new(path: Option<std::path::PathBuf>) -> Self {
        Self { path }
    }

    /// 成功时调用：此后 `Drop` 不再删文件。
    pub(crate) fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for DeleteTargetOnFailure {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// **读取一条原子的完整记录（含净荷）** ✓ —— 补的是"**日志看得到、却不知道改了什么**"这个缺口 ✓。
fn write_revert_group(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let group_id = require_str(args, "group_id")?;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let reverted: std::collections::HashSet<String> = document
        .log()
        .atoms()
        .iter()
        .filter(|atom| atom.kind == AtomKind::Revert)
        .filter_map(|atom| {
            atom.payload
                .get("target")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    let ids: Vec<String> = document
        .log()
        .atoms()
        .iter()
        .filter(|atom| atom.group_id.as_deref() == Some(group_id.as_str()))
        .filter(|atom| !reverted.contains(&atom.id.to_string()))
        .map(|atom| atom.id.to_string())
        .collect();
    if ids.is_empty() {
        return Ok(json!({
            "ok": true,
            "group_id": group_id,
            "reverted_count": 0,
            "failed_count": 0,
            "note": "该组没有可撤销的原子（可能已撤过，或这个 group_id 从未用过）",
        }));
    }
    let inner = json!({ "atom_ids": ids });
    let mut out = write_revert_atoms(ctx, &inner)?;
    out["group_id"] = json!(group_id);
    Ok(out)
}

/// **`revert_to_seq`**：撤销所有 `seq > n` 的笔迹原子（需求 v2 §4.4：阶段回退）。
fn write_revert_to_seq(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let target = optional_count(args, "seq")?.ok_or_else(|| {
        err_detail!(InvalidArgument, "seq 必填（撤销 seq 大于它的笔迹）")
    })?;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let reverted: std::collections::HashSet<String> = document
        .log()
        .atoms()
        .iter()
        .filter(|atom| atom.kind == AtomKind::Revert)
        .filter_map(|atom| {
            atom.payload
                .get("target")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    let ids: Vec<String> = document
        .log()
        .atoms()
        .iter()
        .filter(|atom| (atom.seq) > target)
        .filter(|atom| atom.payload.get("source").is_some())
        .filter(|atom| !reverted.contains(&atom.id.to_string()))
        .map(|atom| atom.id.to_string())
        .collect();
    if ids.is_empty() {
        return Ok(json!({
            "ok": true,
            "seq": target,
            "reverted_count": 0,
            "failed_count": 0,
            "note": "没有需要撤销的笔迹（seq 大于它的一笔都没有）",
        }));
    }
    let inner = json!({"atom_ids": ids});
    let mut out = write_revert_atoms(ctx, &inner)?;
    out["seq"] = json!(target);
    Ok(out)
}

/// **`revert_atoms`**：逐个撤销一组原子（需求 v2 §4.4：「找到坏笔 ⇒ 精准挖掉」）。
fn write_revert_atoms(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let ids: Vec<String> = match args.get("atom_ids").and_then(Value::as_array) {
        Some(list) => list
            .iter()
            .map(|value| {
                value.as_str().map(str::to_owned).ok_or_else(|| {
                    err_detail!(InvalidArgument, "atom_ids 里每一项都要是字符串（原子 id）")
                })
            })
            .collect::<Result<Vec<_>>>()?,
        None => {
            return Err(err_detail!(InvalidArgument, "atom_ids 必须是数组（原子 id 列表）"))
        }
    };
    if ids.is_empty() {
        return Err(err_detail!(InvalidArgument, "atom_ids 不能为空"));
    }
    let mut reverted: Vec<String> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for id in ids {
        let single = json!({"atom_id": id});
        match write_history_atom(ctx, &single, AtomKind::Revert, "atom_id") {
            Ok(_) => reverted.push(id),
            Err(error) => failed.push(json!({"atom_id": id, "error": error.to_string()})),
        }
    }
    Ok(json!({
        "ok": failed.is_empty(),
        "reverted": reverted,
        "reverted_count": reverted.len(),
        "failed": failed,
        "failed_count": failed.len(),
        "note": "逐个撤销；有一条失败也照实报 failed，不假称全部成功",
    }))
}

/// **`try_batch`**：逐笔试算，不落笔（需求 v2 §三：一个部位通常 5~8 笔）。
fn write_try_batch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let label = optional_str(args, "label");
    let strokes = args
        .get("strokes")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            err_detail!(InvalidArgument, "strokes 必须是数组（每项一笔）")
        })?
        .clone();
    if strokes.is_empty() {
        return Err(err_detail!(InvalidArgument, "strokes 不能为空"));
    }
    let mut results: Vec<Value> = Vec::new();
    let mut attempt_ids: Vec<String> = Vec::new();
    let mut total_pixels = 0u64;
    for (index, stroke) in strokes.iter().enumerate() {
        let mut single = stroke.clone();
        single["layer_id"] = json!(layer_id);
        if let Some(label) = label.as_ref() {
            single["label"] = json!(label);
        }
        single["want_image"] = json!(false);
        match write_try_stroke(ctx, &single) {
            Ok(value) => {
                if let Some(id) = value.get("attempt_id").and_then(Value::as_str) {
                    attempt_ids.push(id.to_owned());
                }
                total_pixels += value
                    .get("pixels_touched")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                results.push(value);
            }
            Err(error) => {
                return Err(err_detail!(InvalidArgument, format!("第 {index} 笔试画失败：{error}")))
            }
        }
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for r in &results {
        if let Some(bbox) = r.get("bbox").and_then(Value::as_array) {
            if bbox.len() == 4 {
                let v: Vec<f64> = bbox.iter().filter_map(Value::as_f64).collect();
                if v.len() == 4 {
                    min_x = min_x.min(v[0]);
                    min_y = min_y.min(v[1]);
                    max_x = max_x.max(v[0] + v[2]);
                    max_y = max_y.max(v[1] + v[3]);
                }
            }
        }
    }
    let merged_bbox = if min_x <= max_x && min_y <= max_y {
        json!([min_x, min_y, max_x - min_x, max_y - min_y])
    } else {
        Value::Null
    };
    Ok(json!({
        "ok": true,
        "attempt_ids": attempt_ids,
        "attempt_id": attempt_ids.first().cloned(),
        "count": results.len(),
        "per_stroke": results,
        "bbox": merged_bbox,
        "pixels_touched": total_pixels,
        "pixels_touched_total": total_pixels,
        "note": "逐笔试算、不落笔；顶层 bbox 是各笔的合并包围盒，pixels_touched 是合计；commit_batch(attempt_ids) 按同样顺序贴回",
    }))
}

/// **`commit_batch`**：按顺序把一组试画贴回（需求 v2 §3.2，必须返回 atom_ids 以便整组撤销）。
fn write_commit_batch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    if let Some(single) = args.get("attempt_id").and_then(Value::as_str) {
        let value = write_commit_stroke(ctx, &json!({ "attempt_id": single }))?;
        return Ok(json!({
            "ok": true,
            "atom_ids": value.get("atom_id").cloned().into_iter().collect::<Vec<_>>(),
            "count": 1,
            "committed_as": "bitmap",
            "note": "按单数 attempt_id 提交；批量请传 attempt_ids 数组",
        }));
    }
    let ids: Vec<String> = match args.get("attempt_ids").and_then(Value::as_array) {
        Some(list) => list
            .iter()
            .map(|value| {
                value.as_str().map(str::to_owned).ok_or_else(|| {
                    err_detail!(InvalidArgument, "attempt_ids 里每一项都要是字符串")
                })
            })
            .collect::<Result<Vec<_>>>()?,
        None => {
            return Err(err_detail!(InvalidArgument, "attempt_ids 必须是数组"))
        }
    };
    if ids.is_empty() {
        return Err(err_detail!(InvalidArgument, "attempt_ids 不能为空"));
    }
    let mut atom_ids: Vec<String> = Vec::new();
    for id in &ids {
        let single = json!({ "attempt_id": id });
        let value = write_commit_stroke(ctx, &single)?;
        if let Some(atom) = value.get("atom_id").and_then(Value::as_str) {
            atom_ids.push(atom.to_owned());
        }
    }
    Ok(json!({
        "ok": true,
        "atom_ids": atom_ids,
        "count": atom_ids.len(),
        "committed_as": "bitmap",
        "note": "按传入顺序贴回；atom_ids 可直接交给 revert_atoms 整组撤销",
    }))
}

/// **`discard_stroke`**：把某次试画标成 discarded —— **不写文档**，之后也不能再提交。
fn write_discard_stroke(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let attempt_id = require_str(args, "attempt_id")?;
    cleanup_stale_attempt_dirs();
    let mut map = attempts().lock().map_err(|_| {
        err_detail!(PreconditionFailed, "尝试表锁失败")
    })?;
    let known: Vec<String> = map.keys().take(5).cloned().collect();
    let Some(record) = map.get_mut(&attempt_id) else {
        return Err(err_detail!(ReferenceNotFound, format!("找不到尝试 {attempt_id} ⇒ 现有：{known:?}（先 try_stroke 再 discard_stroke）")));
    };
    if record.status != "pending" {
        return Err(err_detail!(InvalidArgument, format!("尝试 {attempt_id} 已经是 {} ⇒ 只有 pending 的能丢弃", record.status)));
    }
    record.status = "discarded";
    let meta = json!({
        "attempt_id": attempt_id,
        "doc_id": record.doc_id,
        "layer_id": record.layer_id,
        "brush": record.brush,
        "bbox": [record.x0, record.y0, record.x0 + record.width as i32, record.y0 + record.height as i32],
        "width": record.width,
        "height": record.height,
        "painted": record.painted,
        "label": record.label,
        "status": "discarded",
    });
    let dir = attempt_root().join(&ctx.doc_id);
    std::fs::create_dir_all(&dir).ok();
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("log.jsonl"))
    {
        use std::io::Write as _;
        let _ = writeln!(log, "{meta}");
    }
    Ok(json!({
        "ok": true,
        "attempt_id": attempt_id,
        "status": "discarded",
        "note": "已丢弃：文档没被改动，之后 commit_stroke 会拒绝这个编号",
    }))
}

/// **`list_attempts`**：读落盘的 `log.jsonl`，按 label／status 筛，新的在前。
fn read_list_attempts(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let limit = optional_count(args, "limit")?.unwrap_or(20).min(500) as usize;
    let want_label = optional_str(args, "label");
    let want_status = optional_str(args, "status");
    cleanup_stale_attempt_dirs();
    let dir = attempt_root().join(&ctx.doc_id);
    let text = std::fs::read_to_string(dir.join("log.jsonl")).unwrap_or_default();
    let mut hits: Vec<Value> = Vec::new();
    for line in text.lines().rev() {
        if hits.len() >= limit {
            break;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(label) = want_label.as_ref() {
            if entry.get("label").and_then(Value::as_str) != Some(label.as_str()) {
                continue;
            }
        }
        if let Some(status) = want_status.as_ref() {
            if entry.get("status").and_then(Value::as_str) != Some(status.as_str()) {
                continue;
            }
        }
        hits.push(entry);
    }
    Ok(json!({
        "attempts": hits,
        "count": hits.len(),
        "limit": limit,
        "dir": dir.display().to_string(),
        "note": "按写入顺序倒序（新的在前）；记录落在系统临时目录，跨进程重启仍在",
    }))
}

/// **`commit_stroke`**：把某次试画**原样贴回**文档（方案 B：存位图 ⇒ `committed_as=bitmap`）。
fn write_commit_stroke(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let attempt_id = require_str(args, "attempt_id")?;
    let record = {
        let mut map = attempts().lock().map_err(|_| {
            err_detail!(PreconditionFailed, "尝试表锁失败")
        })?;
        let known: Vec<String> = map.keys().take(5).cloned().collect();
        let Some(record) = map.get_mut(&attempt_id) else {
            return Err(err_detail!(ReferenceNotFound, format!("找不到尝试 {attempt_id} ⇒ 现有：{known:?}（先 try_stroke 再 commit_stroke）")));
        };
        if record.status != "pending" {
            return Err(err_detail!(InvalidArgument, format!("尝试 {attempt_id} 已经是 {} ⇒ 同一次只能提交一次", record.status)));
        }
        record.status = "committed";
        AttemptRecord {
            doc_id: record.doc_id.clone(),
            layer_id: record.layer_id.clone(),
            brush: record.brush.clone(),
            x0: record.x0,
            y0: record.y0,
            width: record.width,
            height: record.height,
            rgba: record.rgba.clone(),
            painted: record.painted,
            label: record.label.clone(),
            status: "committed",
            params: record.params.clone(),
            created: record.created,
        }
    };
    if record.doc_id != ctx.doc_id {
        return Err(err_detail!(InvalidArgument, format!("尝试 {attempt_id} 属于文档 {}，当前文档是 {}", record.doc_id, ctx.doc_id)));
    }
    let blob = ctx.workspace.store().put(&record.rgba)?;
    let import_args = json!({
        "layer_id": record.layer_id,
        "bitmap": {
            "blob_hash": blob,
            "size": record.rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {
            "x": record.x0 as f64,
            "y": record.y0 as f64,
            "w": record.width as f64,
            "h": record.height as f64,
        },
        "source": {"kind": "brush", "brush": record.brush},
    });
    ctx.pending_label = record.label.clone();
    let value = write_import_image(ctx, &import_args)?;
    Ok(json!({
        "ok": true,
        "attempt_id": attempt_id,
        "atom_id": value.get("atom_id").cloned().unwrap_or(Value::Null),
        "pixels_touched": record.painted,
        "committed_as": "bitmap",
        "note": "以位图贴回（方案 B）⇒ 与试画逐像素一致；撤销后重建不保证一致",
    }))
}

/// **`try_stroke`**：算一笔但**不落笔**（需求 v2 §二）。
fn write_try_stroke(ctx: &mut ToolContext<'_>, raw_args: &Value) -> Result<Value> {
    cleanup_stale_attempt_dirs();
    if optional_str(raw_args, "based_on").is_none() {
        for key in ["layer_id", "brush", "points"] {
            if raw_args.get(key).is_none() {
                return Err(err_detail!(InvalidArgument, format!("缺少必填参数 {key}（或给 based_on 从上次继承）")));
            }
        }
    }
    let mut merged_owned: Option<Value> = None;
    if let Some(base_id) = optional_str(raw_args, "based_on") {
        let base_params = {
            let map = attempts().lock().map_err(|_| {
                err_detail!(PreconditionFailed, "尝试表锁失败")
            })?;
            match map.get(&base_id) {
                Some(record) => record.params.clone(),
                None => {
                    let known: Vec<String> = map.keys().take(5).cloned().collect();
                    return Err(err_detail!(ReferenceNotFound, format!("找不到 based_on 的尝试 {base_id} ⇒ 现有：{known:?}（先 try_stroke 再继承）")));
                }
            }
        };
        let mut base = base_params.as_object().cloned().unwrap_or_default();
        if let Some(over) = raw_args.as_object() {
            for (key, value) in over {
                if key == "based_on" {
                    continue;
                }
                base.insert(key.clone(), value.clone());
            }
        }
        merged_owned = Some(Value::Object(base));
    }
    let args: &Value = merged_owned.as_ref().unwrap_or(raw_args);
    let layer_id = require_str(args, "layer_id")?;
    let brush = require_str(args, "brush")?;
    let points = parse_brush_points(args)?;
    let size = args.get("size").and_then(Value::as_f64);
    let color = args.get("color");
    let opacity = args.get("opacity").and_then(Value::as_f64);
    let hardness = args.get("hardness").and_then(Value::as_f64);
    let want_image = args
        .get("want_image")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let margin = optional_count(args, "margin")?
        .unwrap_or(16)
        .min(i32::MAX as u64) as i64;
    let sensors = match args.get("sensors") {
        Some(value) if !value.is_null() => brush_sensors_from_value(value)?,
        _ => BrushSensors::default(),
    };
    let paint = paint_brush(
        ctx,
        &brush,
        &points,
        size,
        color,
        None,
        opacity,
        hardness,
        true,
        Some(&layer_id),
        None,
        yanshi_render::color::ColorMixing::Rgb,
        &[],
        None,
        sensors,
        parse_color_space_arg(args)?,
    )?;
    let bbox = [
        paint.x0,
        paint.y0,
        paint.x0 + paint.width as i32,
        paint.y0 + paint.height as i32,
    ];
    let attempt_dir = attempt_root().join(&ctx.doc_id);
    std::fs::create_dir_all(&attempt_dir).ok();
    let attempt_id = format!(
        "at{:x}{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0),
        std::process::id()
    );
    let evicted = {
        let label = optional_str(args, "label");
        let mut map = attempts().lock().map_err(|_| {
            err_detail!(PreconditionFailed, "尝试表锁失败")
        })?;
        map.insert(
            attempt_id.clone(),
            AttemptRecord {
                doc_id: ctx.doc_id.clone(),
                layer_id: layer_id.clone(),
                brush: brush.clone(),
                x0: paint.x0,
                y0: paint.y0,
                width: paint.width,
                height: paint.height,
                rgba: paint.rgba.clone(),
                painted: paint.painted,
                label,
                status: "pending",
                params: args.clone(),
                created: next_attempt_seq(),
            },
        );
        evict_attempts_over_cap(&mut map, &ctx.doc_id, MAX_ATTEMPTS_PER_DOC)
    };
    if let Ok(map_guard) = attempts().lock() {
        if let Some(rec) = map_guard.get(&attempt_id) {
            let _ = std::fs::write(attempt_dir.join(format!("{attempt_id}.rgba")), &rec.rgba);
            let meta = json!({
                "attempt_id": attempt_id,
                "doc_id": rec.doc_id,
                "layer_id": rec.layer_id,
                "brush": rec.brush,
                "bbox": [rec.x0, rec.y0, rec.x0 + rec.width as i32, rec.y0 + rec.height as i32],
                "width": rec.width,
                "height": rec.height,
                "painted": rec.painted,
                "label": rec.label,
                "status": "pending",
            });
            let _ = std::fs::write(
                attempt_dir.join(format!("{attempt_id}.json")),
                meta.to_string(),
            );
            if let Ok(mut log) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(attempt_dir.join("log.jsonl"))
            {
                use std::io::Write as _;
                let _ = writeln!(log, "{meta}");
            }
        }
    }
    for id in &evicted {
        let _ = std::fs::remove_file(attempt_dir.join(format!("{id}.rgba")));
        let _ = std::fs::remove_file(attempt_dir.join(format!("{id}.json")));
    }
    prune_attempt_log(&attempt_dir, MAX_ATTEMPT_LOG_LINES);
    let evicted_count = evicted.len();
    let mut out = json!({
        "ok": true,
        "attempt_id": attempt_id,
        "bbox": bbox,
        "margin": margin,
        "pixels_touched": paint.painted,
        "dab_steps": paint.steps,
        "width": paint.width,
        "height": paint.height,
        "evicted_attempts": evicted,
        "evicted_count": evicted_count,
        "note": "试画不写入文档：没有原子、seq 不变、文件字节数不变",
    });
    if evicted_count > 0 {
        out["note"] = json!(format!(
            "试画不写入文档：没有原子、seq 不变、文件字节数不变；尝试表上限 {MAX_ATTEMPTS_PER_DOC} 条/文档 ⇒ 最旧的 {evicted_count} 条已淘汰（见 evicted_attempts）"
        ));
    }
    out["applied"] = applied_echo(ctx, args);
    let output_path = optional_str(args, "output_path");
    if want_image || output_path.is_some() {
        let (canvas_w, canvas_h) = {
            let doc = ctx.workspace.document_mut(&ctx.doc_id)?;
            (doc.state().width as i64, doc.state().height as i64)
        };
        let x0 = (paint.x0 as i64 - margin).max(0);
        let y0 = (paint.y0 as i64 - margin).max(0);
        let x1 = (paint.x0 as i64 + paint.width as i64 + margin).min(canvas_w);
        let y1 = (paint.y0 as i64 + paint.height as i64 + margin).min(canvas_h);
        let preview_w = (x1 - x0).max(0) as usize;
        let preview_h = (y1 - y0).max(0) as usize;
        let mut preview_rgba = vec![0u8; preview_w * preview_h * 4];
        let dx = (paint.x0 as i64 - x0) as usize;
        let dy = (paint.y0 as i64 - y0) as usize;
        for row in 0..paint.height {
            let source_start = row * paint.width * 4;
            let target_start = ((row + dy) * preview_w + dx) * 4;
            preview_rgba[target_start..target_start + paint.width * 4]
                .copy_from_slice(&paint.rgba[source_start..source_start + paint.width * 4]);
        }
        out["preview_bbox"] = json!([x0, y0, x1, y1]);
        out["preview_width"] = json!(preview_w);
        out["preview_height"] = json!(preview_h);
        if let Some(bytes) =
            yanshi_render::png::encode_png(preview_w as u32, preview_h as u32, &preview_rgba)
        {
            match &output_path {
                Some(raw_path) => {
                    let target = guarded_output_path(raw_path)?;
                    let overwritten = target.exists();
                    std::fs::write(&target, &bytes).map_err(|error| {
                        err_detail!(InvalidArgument, format!("写文件失败：{} ⇒ {error}", target.display()))
                    })?;
                    out["image_file"] = json!({
                        "path": target.display().to_string(),
                        "bytes": bytes.len(),
                        "width": preview_w,
                        "height": preview_h,
                        "mime_type": "image/png",
                        "overwritten": overwritten,
                    });
                }
                None => {
                    out["image"] = json!(base64::encode(&bytes));
                }
            }
        }
    }
    Ok(out)
}

/// 从原子净荷里取一个字符串字段（笔迹的层在顶层，笔刷名在 `source` 里）。
fn payload_str(atom: &yanshi_core::Atom, key: &str) -> Option<String> {
    if let Some(value) = atom.payload.get(key).and_then(Value::as_str) {
        return Some(value.to_owned());
    }
    atom.payload
        .get("source")
        .and_then(|source| source.get(key))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// **`list_atoms`**：按 label／layer_id／brush／since_seq 筛原子，按 seq 倒序（新在前）。
fn read_list_atoms(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let limit = optional_count(args, "limit")?.unwrap_or(20).min(5000) as usize;
    let want_label = optional_str(args, "label");
    let want_layer = optional_str(args, "layer_id");
    let want_brush = optional_str(args, "brush").map(|value| value.to_lowercase());
    let since_seq = optional_count(args, "since_seq")?;
    let want_group = optional_str(args, "group_id");
    let want_thumb = args
        .get("want_thumb")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    const MAX_THUMBS: usize = 20;
    let thumb_size = {
        let asked = optional_count(args, "thumb_size")?.unwrap_or(0);
        u32::try_from(asked).map_err(|_| {
            err_detail!(InvalidArgument, format!("thumb_size 太大（{asked}）⇒ 缩略图边长上限 {}（不许回绕成 0）", u32::MAX))
        })?
    };
    let include_non_stroke = args
        .get("include_non_stroke")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let want_bbox = args
        .get("bbox")
        .and_then(Value::as_array)
        .and_then(|items| {
            if items.len() != 4 {
                return None;
            }
            let nums: Vec<f64> = items.iter().filter_map(Value::as_f64).collect();
            (nums.len() == 4).then(|| (nums[0], nums[1], nums[2], nums[3]))
        });

    let reverted: std::collections::HashSet<String> = document
        .log()
        .atoms()
        .iter()
        .filter(|atom| atom.kind == AtomKind::Revert)
        .filter_map(|atom| {
            atom.payload
                .get("target")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    let offset = optional_count(args, "offset")?.unwrap_or(0) as usize;
    let mut matched = 0usize;
    let mut hidden_non_stroke = 0usize;
    let mut hits: Vec<Value> = Vec::new();
    for atom in document.log().atoms().iter().rev() {
        if let Some(min) = since_seq {
            if (atom.seq) <= min {
                continue;
            }
        }
        if let Some(group) = want_group.as_ref() {
            if atom.group_id.as_ref() != Some(group) {
                continue;
            }
        }
        if let Some(label) = want_label.as_ref() {
            if atom.label.as_ref() != Some(label) {
                continue;
            }
        }
        if let Some(layer) = want_layer.as_ref() {
            if payload_str(atom, "layer_id").as_ref() != Some(layer) {
                continue;
            }
        }
        if reverted.contains(&atom.id.to_string()) {
            continue;
        }
        if let Some((bx, by, bw, bh)) = want_bbox {
            let region = atom.payload.get("region");
            let num = |key: &str| {
                region
                    .and_then(|value| value.get(key))
                    .and_then(Value::as_f64)
                    .unwrap_or(f64::NAN)
            };
            let (rx, ry, rw, rh) = (num("x"), num("y"), num("w"), num("h"));
            if !rx.is_finite() || !ry.is_finite() || !rw.is_finite() || !rh.is_finite() {
                continue;
            }
            let apart = rx + rw < bx || bx + bw < rx || ry + rh < by || by + bh < ry;
            if apart {
                continue;
            }
        }
        if let Some(needle) = want_brush.as_ref() {
            let brush = payload_str(atom, "brush")
                .unwrap_or_default()
                .to_lowercase();
            if !brush.contains(needle.as_str()) {
                continue;
            }
        }
        if !include_non_stroke && atom.payload.get("source").is_none() {
            hidden_non_stroke += 1;
            continue;
        }
        matched += 1;
        if matched <= offset {
            continue;
        }
        if hits.len() > limit {
            continue;
        }
        let origin = payload_str(atom, "origin")
            .unwrap_or_else(|| origin_of(atom.kind, &atom.payload).to_owned());
        let origin = origin.as_str();
        hits.push(json!({
            "atom_id": atom.id.to_string(),
            "seq": atom.seq,
            "kind": kind_label(&atom.kind),
            "origin": origin,
            "stored_origin": payload_str(atom, "origin"),
            "label": atom.label,
            "group_id": atom.group_id,
            "layer_id": payload_str(atom, "layer_id"),
            "brush": payload_str(atom, "brush"),
            "timestamp": atom.timestamp,
            "region": atom.payload.get("region").cloned().unwrap_or(Value::Null),
        }));
    }
    let mut thumbs = 0usize;
    let mut skipped: Vec<String> = Vec::new();
    if want_thumb {
        for hit in hits.iter_mut() {
            let region = hit.get("region").cloned().unwrap_or(Value::Null);
            let num = |key: &str| region.get(key).and_then(Value::as_f64).unwrap_or(0.0);
            let (rx, ry, rw, rh) = (num("x"), num("y"), num("w"), num("h"));
            let id = hit
                .get("atom_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if thumbs >= MAX_THUMBS || rw <= 0.0 || rh <= 0.0 || rw > 256.0 || rh > 256.0 {
                skipped.push(id);
                continue;
            }
            let bbox = yanshi_core::Bbox::new(rx, ry, rw, rh);
            let (w, h, pixels) = match ctx.workspace.render_region_raw(&ctx.doc_id, bbox) {
                Ok(rendered) => rendered,
                Err(error) => {
                    skipped.push(format!("{id}: 渲染失败: {error}"));
                    continue;
                }
            };
            if w > 0 && h > 0 {
                let (ew, eh, ebytes): (u32, u32, Vec<u8>) =
                    if thumb_size > 0 && (w > thumb_size || h > thumb_size) {
                        let (wu, hu) = (w as usize, h as usize);
                        let long = wu.max(hu);
                        let nw = (wu * thumb_size as usize / long).max(1);
                        let nh = (hu * thumb_size as usize / long).max(1);
                        let mut small = vec![0u8; nw * nh * 4];
                        for yy in 0..nh {
                            let sy = (yy * hu / nh).min(hu - 1);
                            for xx in 0..nw {
                                let sx = (xx * wu / nw).min(wu - 1);
                                let si = (sy * wu + sx) * 4;
                                let di = (yy * nw + xx) * 4;
                                small[di..di + 4].copy_from_slice(&pixels[si..si + 4]);
                            }
                        }
                        (nw as u32, nh as u32, small)
                    } else {
                        (w, h, pixels.clone())
                    };
                if let Some(png) = yanshi_render::png::encode_png(ew, eh, &ebytes) {
                    hit["thumbnail"] = json!(base64::encode(&png));
                    thumbs += 1;
                }
            }
        }
    }
    let has_more = limit > 0 && hits.len() > limit;
    hits.truncate(limit);
    let truncated = has_more;
    Ok(json!({
        "atoms": hits,
        "count": hits.len(),
        "total": matched,
        "hidden_non_stroke": hidden_non_stroke,
        "offset": offset,
        "truncated": truncated,
        "has_more": truncated,
        "limit": limit,
        "thumbnail_count": thumbs,
        "thumbnail_skipped": skipped,
        "note": "按 seq 倒序（新的在前）；用 `offset` 翻页，`truncated`/`has_more` 为真表示满页；\
                 **`kind` 是存储形态**（笔触在库里也是 `import_image`）⇒ 判来源请看 `origin`（drawn/imported/generated/system）",
    }))
}

fn read_get_atom(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let atom_id = require_str(args, "atom_id")?;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let atom = document.log().get(&atom_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("原子 {atom_id} 不在日志里"))
    })?;
    Ok(json!({
        "atom_id": atom.id.to_string(),
        "seq": atom.seq,
        "kind": kind_label(&atom.kind),
        "actor": atom.actor.to_string(),
        "session": atom.session.to_string(),
        "timestamp": atom.timestamp,
        "message": atom.message,
        "label": atom.label,
        "changeset_id": atom.changeset_id.as_ref().map(|id| id.to_string()),
        "parents": atom.parents.iter().map(|id| id.to_string()).collect::<Vec<_>>(),
        "payload": atom.payload,
    }))
}

/// **列出评论** ✓（协作通道的可读一侧 ✓）。
fn read_list_comments(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let since = optional_count(args, "since_seq")?.unwrap_or(0);
    let limit = optional_count(args, "limit")?.unwrap_or(50).clamp(1, 500) as usize;
    let actor = optional_str(args, "actor");
    let object_id = optional_str(args, "object_id");
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let mut comments = Vec::new();
    for atom in document.log().iter() {
        if atom.kind != AtomKind::Comment {
            continue;
        }
        let seq = atom.seq;
        if seq <= since {
            continue;
        }
        let actor_id = atom.actor.to_string();
        if let Some(wanted) = &actor {
            if &actor_id != wanted {
                continue;
            }
        }
        let payload = &atom.payload;
        let target_object = payload
            .get("object_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(wanted) = &object_id {
            if target_object.as_deref() != Some(wanted.as_str()) {
                continue;
            }
        }
        comments.push(json!({
            "atom_id": atom.id.to_string(),
            "seq": seq,
            "actor": actor_id,
            "session": atom.session.to_string(),
            "text": payload.get("text").and_then(Value::as_str).unwrap_or_default(),
            "target_atom": payload.get("target_atom").and_then(Value::as_str),
            "object_id": target_object,
            "timestamp": atom.timestamp,
        }));
    }
    let count = comments.len();
    let truncated = count > limit;
    comments.truncate(limit);
    let returned = comments.len();
    let next_since = comments
        .last()
        .and_then(|item| item.get("seq"))
        .and_then(Value::as_u64)
        .unwrap_or(since);
    comments.reverse();
    Ok(json!({
        "comments": comments,
        "count": count,
        "returned": returned,
        "truncated": truncated,
        "limit": limit,
        "next_since": next_since,
    }))
}

/// 列出建议及其状态：状态由后续的 accept/reject 原子推导。
fn read_list_suggestions(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let filter = optional_str(args, "status");
    let since = optional_count(args, "since_seq")?.unwrap_or(0);
    let limit = optional_count(args, "limit")?.unwrap_or(50).clamp(1, 500) as usize;
    let offset = optional_count(args, "offset")?.unwrap_or(0) as usize;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let log = document.log();
    let mut accepted: BTreeSet<String> = BTreeSet::new();
    let mut rejected: BTreeMap<String, String> = BTreeMap::new();
    for atom in log.iter() {
        match atom.kind {
            AtomKind::AcceptSuggestion => {
                if let Some(target) = atom.payload.get("target_atom_id").and_then(Value::as_str) {
                    accepted.insert(target.to_owned());
                }
            }
            AtomKind::RejectSuggestion => {
                if let Some(target) = atom.payload.get("target_atom_id").and_then(Value::as_str) {
                    let reason = atom
                        .payload
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    rejected.insert(target.to_owned(), reason);
                }
            }
            _ => {}
        }
    }
    let mut suggestions = Vec::new();
    for atom in log.iter() {
        if atom.kind != AtomKind::Suggest || atom.seq <= since {
            continue;
        }
        let status = if accepted.contains(&atom.id) {
            "accepted"
        } else if rejected.contains_key(&atom.id) {
            "rejected"
        } else {
            "pending"
        };
        if let Some(filter) = filter.as_deref() {
            if filter != status {
                continue;
            }
        }
        suggestions.push(json!({
            "suggestion_id": atom.id,
            "seq": atom.seq,
            "actor": atom.actor,
            "annotation_id": atom.payload.get("annotation_id").cloned().unwrap_or(Value::Null),
            "summary": atom.payload.get("summary").cloned().unwrap_or(Value::Null),
            "priority": atom.payload.get("priority").cloned().unwrap_or(json!(5)),
            "patch": atom.payload.get("patch").cloned().unwrap_or(Value::Null),
            "status": status,
            "reason": rejected.get(&atom.id).cloned().unwrap_or_default(),
        }));
    }
    suggestions.sort_by(|left, right| {
        let left_priority = left["priority"].as_i64().unwrap_or(5);
        let right_priority = right["priority"].as_i64().unwrap_or(5);
        right_priority.cmp(&left_priority).then(
            left["seq"]
                .as_u64()
                .unwrap_or(0)
                .cmp(&right["seq"].as_u64().unwrap_or(0)),
        )
    });
    let total = suggestions.len();
    let pending = suggestions
        .iter()
        .filter(|suggestion| suggestion["status"] == json!("pending"))
        .count();
    let pending_patches: Vec<(String, SuggestScope)> = suggestions
        .iter()
        .filter(|suggestion| suggestion["status"] == json!("pending"))
        .filter_map(|suggestion| {
            let id = suggestion["suggestion_id"].as_str()?.to_owned();
            let patch = suggestion["patch"].as_array()?;
            Some((id, suggestion_scope(patch)))
        })
        .collect();
    let mut conflicts = Vec::new();
    for (index, (left_id, left)) in pending_patches.iter().enumerate() {
        for (right_id, right) in pending_patches.iter().skip(index + 1) {
            if let Some(reason) = scopes_conflict(left, right) {
                conflicts.push(json!({
                    "suggestion_id": left_id,
                    "conflicts_with": right_id,
                    "reason": reason,
                }));
            }
        }
    }

    let page: Vec<Value> = suggestions.into_iter().skip(offset).take(limit).collect();
    Ok(json!({
        "suggestions": page,
        "conflicts": conflicts,
        "pending": pending,
        "total": total,
        "offset": offset,
        "limit": limit,
        "since_seq": since,
    }))
}

fn write_comment(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let text = require_str(args, "text")?;
    let mut payload = json!({ "text": text });
    if let Some(target) = optional_str(args, "target_atom") {
        payload["target_atom"] = json!(target);
    }
    if let Some(object_id) = optional_str(args, "object_id") {
        payload["object_id"] = json!(object_id);
    }
    let result = ctx.commit(AtomKind::Comment, payload)?;
    finish_mutation(ctx, &result, None)
}

fn write_checkpoint(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let name = optional_str(args, "name")
        .unwrap_or_else(|| format!("ckpt_{}", yanshi_core::Ulid::new().encode()));
    let checkpoint_id = format!("ckpt_{}", yanshi_core::Ulid::new().encode());
    let anchor_seq = {
        let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?;
        document.head_seq()
    };
    let mut payload = json!({
        "checkpoint_id": checkpoint_id,
        "name": name,
        "anchor_seq": anchor_seq,
    });
    if let Some(message) = optional_str(args, "message") {
        payload["message"] = json!(message);
    }
    let result = ctx.commit(AtomKind::CreateCheckpoint, payload)?;
    let snapshot = ctx
        .workspace
        .document_mut(&ctx.doc_id)?
        .snapshot_now(ctx.now)
        .ok();
    let mut response = finish_mutation(ctx, &result, None)?;
    response["checkpoint_id"] = json!(checkpoint_id);
    response["snapshot_id"] = json!(snapshot);
    Ok(response)
}

fn write_declare_head(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let base_type = require_str(args, "base_type")?;
    let base_id = require_str(args, "base_id")?;
    let base = match base_type.as_str() {
        "atom" | "declare_head" => HeadBase::Atom(base_id.clone()),
        "checkpoint" => HeadBase::Checkpoint(base_id.clone()),
        other => {
            return Err(err_detail!(InvalidArgument, format!("base_type 必须是 atom 或 checkpoint，得到 {other}")))
        }
    };
    let reason = optional_str(args, "reason");
    let atom = ctx
        .workspace
        .document(&ctx.doc_id)
        .ok_or_else(|| {
            err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
        })?
        .declare_head_atom(&ctx.actor, &ctx.session, base, reason.as_deref());
    let result = ctx
        .workspace
        .commit(&ctx.doc_id, atom, &ctx.actor, ctx.owner)?;
    finish_mutation(ctx, &result, None)
}

fn write_revert_to(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let atom_id = require_str(args, "atom_id")?;
    let result = ctx.commit(
        AtomKind::DeclareHead,
        json!({"base": {"type": "atom", "id": atom_id}, "reason": "revert_to"}),
    )?;
    finish_mutation(ctx, &result, None)
}

fn write_restore_checkpoint(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let checkpoint_id = require_str(args, "checkpoint_id")?;
    let result = ctx.commit(
        AtomKind::DeclareHead,
        json!({"base": {"type": "checkpoint", "id": checkpoint_id}, "reason": "restore_checkpoint"}),
    )?;
    finish_mutation(ctx, &result, None)
}

/// **P2-7**：batch 上限与分段 ——
const BATCH_MAX_CALLS: usize = 500;
const BATCH_SEGMENT_CALLS: usize = 100;

/// **P2-7**：batch 段边界水位检查 —— 任一触发即提前停止（已提交的保留，不回滚 ✓）：
const BATCH_RSS_LIMIT_DEFAULT_MB: u64 = 4 * 1024;

/// **A 期**：水位解析（纯函数，可单测 ✓）—— 解析失败 / 为 0 ⇒ 回退缺省
fn parse_batch_rss_limit_mb(text: Option<&str>) -> u64 {
    text.and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|limit| *limit >= 1)
        .unwrap_or(BATCH_RSS_LIMIT_DEFAULT_MB)
}

fn batch_rss_limit_mb() -> u64 {
    parse_batch_rss_limit_mb(std::env::var("YANSHI_BATCH_RSS_LIMIT_MB").ok().as_deref())
}

/// **A 期**：触发回执与正常回执共用的两个上限当前值 —— 只加字段，不改现有字段语义 ✓。
fn batch_memory_limits_json() -> Value {
    json!({
        "batch_rss_limit_mb": batch_rss_limit_mb(),
        "doc_memory_budget_mb": Workspace::memory_budget_bytes() / (1_024 * 1_024),
    })
}

/// **报告 5 第 8 项：batch 回执事前压力信号** —— cgroup SIGKILL 事后无法打日志，
fn batch_memory_pressure_level(rss_mb: Option<u64>, rss_limit_mb: u64) -> &'static str {
    let Some(rss) = rss_mb else {
        return "unknown";
    };
    if rss_limit_mb == 0 {
        return "critical";
    }
    let ratio_x100 = rss as u128 * 100 / rss_limit_mb as u128;
    if ratio_x100 >= 100 {
        "critical"
    } else if ratio_x100 >= 75 {
        "high"
    } else if ratio_x100 >= 50 {
        "moderate"
    } else {
        "low"
    }
}

/// **报告 5 第 8 项**：往一条 batch 回执上挂实时信号 —— 两字段与 `memory_limits` 并列：
fn attach_batch_memory_signal(response: &mut Value) {
    let limit = batch_rss_limit_mb();
    let rss = proc_rss_mb();
    response["server_rss_mb"] = json!(rss);
    response["memory_pressure"] = json!(batch_memory_pressure_level(rss, limit));
}

fn batch_watermark_reason() -> Option<String> {
    batch_watermark_reason_for(proc_rss_mb(), proc_mem_available_mb())
}

/// **P2-7**：水位谓词（纯函数，可单测 ✓）—— 读数是参数，`batch_watermark_reason` 只负责取数 ✓。
fn batch_watermark_reason_for(
    rss_mb: Option<u64>,
    mem_available_mb: Option<u64>,
) -> Option<String> {
    batch_watermark_reason_for_limit(rss_mb, mem_available_mb, batch_rss_limit_mb())
}

/// **A 期**：水位谓词的显式水位版（纯函数）—— 覆盖逻辑本身可单测，不碰进程环境变量 ✓。
fn batch_watermark_reason_for_limit(
    rss_mb: Option<u64>,
    mem_available_mb: Option<u64>,
    rss_limit_mb: u64,
) -> Option<String> {
    const MEM_AVAILABLE_FLOOR_MB: u64 = 512;
    if let Some(rss) = rss_mb {
        if rss > rss_limit_mb {
            return Some(format!(
                "进程 RSS {rss}MB 超过 {rss_limit_mb}MB 上限 ⇒ 提前停止，不再开始新子调用（已提交的保留）"
            ));
        }
    }
    if let Some(available) = mem_available_mb {
        if available < MEM_AVAILABLE_FLOOR_MB {
            return Some(format!(
                "系统可用内存 {available}MB 低于 {MEM_AVAILABLE_FLOOR_MB}MB 下限 ⇒ 提前停止，不再开始新子调用（已提交的保留）"
            ));
        }
    }
    None
}

/// **每笔取证摘要**（D1，期 2b）：`batch` 响应顶层 `stroke_evidence` 的一项 ——
fn batch_stroke_evidence(index: usize, name: &str, value: &Value, failed: bool) -> Value {
    if failed {
        return json!({
            "index": index,
            "tool": name,
            "ok": false,
            "error": value.clone(),
        });
    }
    let Some(_) = value.get("painted_pixels").and_then(Value::as_u64) else {
        return json!({"index": index, "tool": name, "ok": true});
    };
    let clipped = value
        .get("painted_pixels_clipped")
        .and_then(Value::as_u64)
        .or_else(|| value.get("painted_pixels").and_then(Value::as_u64));
    let delta = value
        .get("max_channel_delta")
        .and_then(Value::as_u64)
        .or_else(|| value.get("paint_delta").and_then(Value::as_u64));
    json!({
        "index": index,
        "tool": name,
        "ok": true,
        "landed": value.get("landed").cloned().unwrap_or(Value::Null),
        "painted_pixels_clipped": clipped.map(Value::from).unwrap_or(Value::Null),
        "ink_mass": value.get("ink_mass").cloned().unwrap_or(Value::Null),
        "max_channel_delta": delta.map(Value::from).unwrap_or(Value::Null),
    })
}

/// **batch `validate_only` 干跑回执**（报告 4 小修，opt-in，缺省关）：
fn batch_validate_only(ctx: &ToolContext<'_>, registry: &ToolRegistry, calls: &[Value]) -> Value {
    let mut failed_calls: Vec<Value> = Vec::new();
    let mut validated_calls: Vec<Value> = Vec::new();
    for (call_index, call) in calls.iter().enumerate() {
        let name = call
            .get("tool")
            .or_else(|| call.get("name"))
            .and_then(Value::as_str);
        let Some(name) = name else {
            failed_calls.push(json!({
                "index": call_index,
                "name": Value::Null,
                "error": error_response(&err_detail!(InvalidArgument, "batch 子调用缺少 tool/name（validate_only 校验失败）")),
            }));
            validated_calls.push(json!({"index": call_index, "tool": Value::Null, "ok": false}));
            continue;
        };
        let arguments = call
            .get("arguments")
            .or_else(|| call.get("args"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let failure: Option<YanshiError> = if name == "batch" {
            Some(err_detail!(InvalidArgument, "batch 不允许嵌套"))
        } else {
            match registry.get(name) {
                None => Some(err_detail!(InvalidArgument, format!("batch 中的工具 {name} 不存在"))),
                Some(spec) => validate_args(spec, &arguments).err(),
            }
        };
        match failure {
            Some(error) => {
                failed_calls.push(json!({
                    "index": call_index,
                    "name": name,
                    "error": error_response(&error),
                }));
                validated_calls.push(json!({"index": call_index, "tool": name, "ok": false}));
            }
            None => {
                validated_calls.push(json!({"index": call_index, "tool": name, "ok": true}));
            }
        }
    }
    let fail_count = failed_calls.len();
    let total = calls.len();
    let head = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.head_seq())
        .unwrap_or(0);
    let mut response = json!({
        "ok": fail_count == 0,
        "validate_only": true,
        "validated": fail_count == 0,
        "executed": false,
        "failed_calls": failed_calls,
        "validated_calls": validated_calls,
        "ok_count": total - fail_count,
        "fail_count": fail_count,
        "all_ok": fail_count == 0,
        "count": total,
        "atom_ids": [],
        "changeset_id": Value::Null,
        "head": head,
    });
    if fail_count > 0 {
        response["error"] = json!(format!(
            "validate_only：{fail_count}/{total} 个子调用校验失败，见 failed_calls（未执行、零原子落下）"
        ));
    }
    response
}

fn write_batch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let calls = require_object(args, "calls")?;
    let calls = calls.as_array().ok_or_else(|| missing("calls"))?;
    if calls.is_empty() {
        return Err(err_detail!(InvalidArgument, "batch 至少需要一个调用"));
    }
    if calls.len() > BATCH_MAX_CALLS {
        return Err(err_detail!(InvalidArgument, format!("batch 一次最多 {BATCH_MAX_CALLS} 个调用，得到 {} ⇒ 拆成多个 batch 再调", calls.len())));
    }
    for (call_index, call) in calls.iter().enumerate() {
        let sub_doc_id = call
            .get("arguments")
            .or_else(|| call.get("args"))
            .and_then(|arguments| arguments.get("doc_id"))
            .and_then(Value::as_str);
        if let Some(sub_doc_id) = sub_doc_id {
            if sub_doc_id != ctx.doc_id {
                return Err(err_detail!(InvalidArgument, format!("batch 第 {call_index} 个子调用的 doc_id 是 {sub_doc_id}，与本批 doc_id {} 不一致 ⇒ 整批拒绝（一个 batch 只写一个文档；请把子调用拆到与本批 doc_id 相同的 batch 里）", ctx.doc_id)));
            }
        }
    }
    let registry = ToolRegistry::full();
    if optional_bool(args, "validate_only").unwrap_or(false) {
        return Ok(batch_validate_only(ctx, &registry, calls));
    }
    let changeset = Changeset::new_id();
    let previous_silent = ctx.silent;
    if optional_bool(args, "silent").unwrap_or(true) {
        ctx.silent = true;
    }
    let batch_wait = optional_bool(args, "wait_for_render");
    let previous_wait = ctx.wait_for_render;
    if let Some(wait) = batch_wait {
        ctx.set_wait_for_render(wait);
    }
    let previous_preview = ctx.preview;
    let previous_message = std::mem::replace(&mut ctx.batch_message, optional_str(args, "message"));
    let slim_receipt = optional_bool(args, "slim_receipt").unwrap_or(false);
    let preview_every = optional_count(args, "preview_every_n_strokes")?.unwrap_or(0);
    let preview_interval_ms = optional_count(args, "preview_interval_ms")?.unwrap_or(0);
    let mut last_preview = std::time::Instant::now();
    let previous = ctx.changeset.replace(changeset.clone());
    let mut results = Vec::new();
    let mut atom_ids = Vec::new();
    let mut cancelled: Option<YanshiError> = None;
    let mut failed_calls: Vec<Value> = Vec::new();
    let mut stopped_early: Option<String> = None;

    let mut stroke_evidence: Vec<Value> = Vec::new();
    let mut painted_total: u64 = 0;
    let mut painted_clipped_total: u64 = 0;
    let mut stroke_calls: u64 = 0;
    for (call_index, call) in calls.iter().enumerate() {
        if let Err(error) = ctx.check_cancelled() {
            cancelled = Some(error);
            break;
        }
        if call_index % BATCH_SEGMENT_CALLS == 0 {
            if let Some(reason) = batch_watermark_reason() {
                stopped_early = Some(reason);
                break;
            }
        }
        let due_by_count = preview_every > 0 && (call_index as u64 + 1) % preview_every == 0;
        let due_by_time = preview_interval_ms > 0
            && last_preview.elapsed().as_millis() as u64 >= preview_interval_ms;
        let want_preview = due_by_count || due_by_time;
        let saved_silent = ctx.silent;
        if want_preview {
            ctx.silent = false;
        }
        let saved_wait = ctx.wait_for_render;
        let saved_preview = ctx.preview;
        let name = call
            .get("tool")
            .or_else(|| call.get("name"))
            .and_then(Value::as_str)
            .ok_or_else(|| missing("calls[].tool"))?;
        if name == "batch" {
            ctx.changeset = previous;
            ctx.batch_message = previous_message;
            ctx.set_wait_for_render(previous_wait);
            ctx.preview = previous_preview;
            return Err(err_detail!(InvalidArgument, "batch 不允许嵌套"));
        }
        let arguments = call
            .get("arguments")
            .or_else(|| call.get("args"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let failed_before = failed_calls.len();
        let value = match registry.get(name) {
            Some(spec) => match validate_args(spec, &arguments) {
                Err(error) => {
                    let error = if name == "brush_stroke" {
                        missing_layer_id_with_layers(ctx, error)
                    } else {
                        error
                    };
                    let rendered = error_response(&error);
                    failed_calls.push(serde_json::json!({
                        "index": call_index,
                        "name": name,
                        "error": rendered,
                    }));
                    rendered
                }
                Ok(()) => match dispatch(spec, ctx, &arguments) {
                    Ok(value) => ok_response(value),
                    Err(error) => {
                        let rendered = error_response(&error);
                        failed_calls.push(serde_json::json!({
                            "index": call_index,
                            "name": name,
                            "error": rendered,
                        }));
                        rendered
                    }
                },
            },
            None => {
                let rendered = error_response(&err_detail!(InvalidArgument, format!("batch 中的工具 {name} 不存在")));
                failed_calls.push(serde_json::json!({
                    "index": call_index,
                    "name": name,
                    "error": rendered,
                }));
                rendered
            }
        };
        if let Some(wait) = batch_wait {
            ctx.set_wait_for_render(wait);
        } else {
            ctx.set_wait_for_render(saved_wait);
        }
        ctx.preview = saved_preview;
        if let Some(atom_id) = value.get("atom_id").and_then(Value::as_str) {
            atom_ids.push(json!(atom_id));
        }
        if let Some(painted) = value.get("painted_pixels").and_then(Value::as_u64) {
            painted_total += painted;
            stroke_calls += 1;
            painted_clipped_total += value
                .get("painted_pixels_clipped")
                .and_then(Value::as_u64)
                .unwrap_or(painted);
        }
        stroke_evidence.push(batch_stroke_evidence(
            call_index,
            name,
            &value,
            failed_calls.len() > failed_before,
        ));
        results.push(json!({"tool": name, "result": value}));
        if want_preview {
            last_preview = std::time::Instant::now();
            if due_by_time {
                let size = ctx
                    .workspace
                    .document(&ctx.doc_id)
                    .map(|document| (document.state().width, document.state().height));
                if let Some((width, height)) = size {
                    if width > 0 && height > 0 {
                        let bbox = yanshi_core::Bbox::new(0.0, 0.0, width as f64, height as f64);
                        if let Ok((_, _, pixels)) =
                            ctx.workspace.render_region_raw(&ctx.doc_id, bbox)
                        {
                            if let Some(png) =
                                yanshi_render::png::encode_png(width, height, &pixels)
                            {
                                let _ = ctx.workspace.cache_full_frame_png(&ctx.doc_id, &png);
                            }
                        }
                    }
                }
            }
        }
        ctx.silent = saved_silent;
    }
    ctx.changeset = previous;
    ctx.silent = previous_silent;
    ctx.set_wait_for_render(previous_wait);
    ctx.preview = previous_preview;
    if let Some(error) = cancelled {
        let outcome = revert_changeset_atoms(ctx, &changeset);
        let (reverted, ok) = match outcome {
            Ok((count, _)) => (count, true),
            Err(_) => (0, false),
        };
        let mut response = error_response(&error);
        response["rolled_back"] = json!({
            "changeset_id": changeset,
            "reverted": reverted,
            "ok": ok,
            "completed_calls": results.len(),
            "total_calls": calls.len(),
        });
        response["execution"] = execution_report(ctx);
        attach_batch_memory_signal(&mut response);
        return Ok(response);
    }
    let head = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.head_seq())
        .unwrap_or(0);
    if let Some(reason) = stopped_early {
        let mut response = error_response(&err_detail!(ResourceExhausted, reason));
        response["stopped_early"] = json!(true);
        response["memory_limits"] = batch_memory_limits_json();
        attach_batch_memory_signal(&mut response);
        response["completed_calls"] = json!(results.len());
        response["total_calls"] = json!(calls.len());
        response["segments_completed"] = json!(results.len() / BATCH_SEGMENT_CALLS);
        response["changeset_id"] = json!(changeset);
        response["calls"] = if slim_receipt {
            json!([])
        } else {
            json!(results)
        };
        if slim_receipt {
            response["slim_receipt"] = json!(true);
            response["omitted_calls"] = json!(results.len());
        }
        response["count"] = json!(results.len());
        response["ok_count"] = json!(results.len().saturating_sub(failed_calls.len()));
        response["fail_count"] = json!(failed_calls.len());
        response["all_ok"] = json!(failed_calls.is_empty());
        response["atom_ids"] = json!(atom_ids);
        response["head"] = json!(head);
        response["execution"] = execution_report(ctx);
        return Ok(response);
    }
    let preview_value = if args
        .get("preview")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let (width, height) = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| (document.state().width, document.state().height))
            .unwrap_or((256, 256));
        let request = json!({
            "region": {"x": 0.0, "y": 0.0, "width": width as f64, "height": height as f64},
            "include_image": true,
            "max_px": 4_000_000,
        });
        read_render_region(ctx, &request)?
    } else {
        Value::Null
    };
    let failed_n = failed_calls.len();
    let total_n = results.len();
    let calls_json = if slim_receipt {
        json!([])
    } else {
        json!(results)
    };
    let failure_summary = match failed_calls.first() {
        None => Value::Null,
        Some(first) => {
            let first_error = first.get("error").cloned().unwrap_or(Value::Null);
            let detail = first_error
                .get("context")
                .and_then(|context| context.get("detail"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let code = first_error
                .get("error_code")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let reason = if detail.is_empty() {
                code.clone()
            } else {
                detail
            };
            json!({
                "fail_count": failed_n,
                "first_index": first.get("index").cloned().unwrap_or(Value::Null),
                "first_tool": first.get("name").cloned().unwrap_or(Value::Null),
                "first_error_code": code,
                "first_error": reason,
            })
        }
    };
    let mut response = json!({
        "ok": failed_n == 0,
        "failed_calls": failed_calls,
        "failure_summary": failure_summary,
        "stroke_calls": stroke_calls,
        "painted_total": painted_total,
        "painted_clipped_total": painted_clipped_total,
        "ok_count": results.len().saturating_sub(failed_calls.len()),
        "fail_count": failed_calls.len(),
        "all_ok": failed_calls.is_empty(),
        "warnings": if failed_calls.is_empty() {
            Value::Null
        } else {
            json!([format!(
                "{}/{} 个子调用失败 ⇒ 顶层 ok 即全成（ok == all_ok，现在是 {}）；\
                 看 failed_calls（含每个的错误）",
                failed_calls.len(),
                results.len(),
                failed_calls.is_empty()
            )])
        },

        "preview": preview_value,
        "changeset_id": changeset,
        "segments_completed": results.len() / BATCH_SEGMENT_CALLS,
        "stopped_early": false,
        "memory_limits": batch_memory_limits_json(),
        "wait_for_render": batch_wait.map(Value::Bool).unwrap_or(Value::Null),
        "calls": calls_json,
        "stroke_evidence": stroke_evidence,
        "count": results.len(),
        "atom_ids": atom_ids,
        "head": head,
        "execution": execution_report(ctx),
    });
    if slim_receipt {
        response["slim_receipt"] = json!(true);
        response["omitted_calls"] = json!(total_n);
    }
    if failed_n > 0 {
        response["error"] = json!(format!(
            "{failed_n}/{total_n} 个子调用失败，见 failed_calls"
        ));
    }
    attach_batch_memory_signal(&mut response);
    Ok(response)
}

/// **这次调用是"同步做完"还是"把活留到下一次渲染"** ✓（外部测试报告 P1 的相关项）。
fn execution_report(ctx: &ToolContext<'_>) -> Value {
    let pending = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.jobs().pending().len())
        .unwrap_or(0);
    let deferred = pending > 0;
    json!({
        "mode": if deferred { "deferred" } else { "synchronous" },
        "deferred": deferred,
        "pending_jobs": pending,
        "waited_for_render": ctx.wait_for_render,
        "reason": if deferred && !ctx.wait_for_render {
            "wait_for_render=false：重型原子的渲染 job 留到下一次渲染 ✓"
        } else if deferred {
            "仍有未完成的渲染 job（预算用尽或渲染失败）✓"
        } else {
            ""
        },
    })
}

fn annotation_target(value: &Value) -> Result<AnnotationTarget> {
    let kind = value
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or("region");
    match kind {
        "object" => {
            let object_id = value
                .get("object_id")
                .and_then(Value::as_str)
                .ok_or_else(|| missing("target.object_id"))?;
            Ok(AnnotationTarget::Object {
                object_id: object_id.to_owned(),
            })
        }
        _ => {
            let bbox = value
                .get("bbox")
                .map(parse_bbox)
                .transpose()?
                .or_else(|| Bbox::from_value(value))
                .ok_or_else(|| missing("target.bbox"))?;
            Ok(AnnotationTarget::Region { bbox })
        }
    }
}

fn write_create_annotation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let annotation_type = AnnotationType::parse(&require_str(args, "type")?)?;
    let intent = AnnotationIntent::parse(&require_str(args, "intent")?)?;
    let target = annotation_target(require_object(args, "target")?)?;
    let content = optional_str(args, "content").unwrap_or_default();
    let head_seq = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.head_seq())
        .unwrap_or(0);
    let document = ctx.workspace.document_mut(&ctx.doc_id)?;
    let id = document.annotations_mut().create(
        &ctx.doc_id,
        &ctx.actor,
        head_seq,
        NewAnnotation {
            annotation_type,
            target,
            content,
            intent,
            suggestion_id: optional_str(args, "suggestion_id"),
        },
        ctx.now,
    );
    let pending = document.annotations().pending_count();
    document.broadcaster_mut().publish_annotations(pending);
    Ok(json!({"annotation_id": id, "pending": pending, "head_seq": head_seq}))
}

fn write_update_annotation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let id = require_str(args, "annotation_id")?;
    let content = optional_str(args, "content");
    let intent = optional_str(args, "intent")
        .map(|text| AnnotationIntent::parse(&text))
        .transpose()?;
    let reopen = match optional_str(args, "status") {
        None => false,
        Some(status) if status == "pending" => true,
        Some(other) => {
            return Err(err_detail!(InvalidArgument, format!("update_annotation 的 status 只支持 pending（重开），得到 {other}；解决/拒绝请用 resolve_annotation / reject_annotation")))
        }
    };
    let document = ctx.workspace.document_mut(&ctx.doc_id)?;
    let annotation = document
        .annotations_mut()
        .update(&id, content, intent, None, ctx.now)?;
    let annotation = if reopen {
        document.annotations_mut().reopen(&id, ctx.now)?
    } else {
        annotation
    };
    Ok(json!({"annotation": annotation, "pending": document.annotations().pending_count()}))
}

fn write_delete_annotation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let id = require_str(args, "annotation_id")?;
    let document = ctx.workspace.document_mut(&ctx.doc_id)?;
    let annotation = document.annotations_mut().delete(&id, ctx.now)?;
    Ok(json!({ "annotation": annotation }))
}

fn write_resolve_annotation(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    status: AnnotationStatus,
) -> Result<Value> {
    let id = require_str(args, "annotation_id")?;
    let atom_id = optional_str(args, "atom_id");
    let document = ctx.workspace.document_mut(&ctx.doc_id)?;
    let annotation = match status {
        AnnotationStatus::Resolved => document.annotations_mut().resolve(&id, atom_id, ctx.now)?,
        _ => document.annotations_mut().reject(&id, ctx.now)?,
    };
    let pending = document.annotations().pending_count();
    Ok(json!({"annotation": annotation, "pending": pending}))
}

fn annotation_filter(args: &Value) -> Result<AnnotationFilter> {
    Ok(AnnotationFilter {
        status: optional_str(args, "status")
            .map(|text| AnnotationStatus::parse(&text))
            .transpose()?,
        actor: optional_str(args, "actor"),
        intent: optional_str(args, "intent")
            .map(|text| AnnotationIntent::parse(&text))
            .transpose()?,
        object_id: optional_str(args, "object_id"),
        suggestion_id: optional_str(args, "suggestion_id"),
    })
}

fn read_list_annotations(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let filter = annotation_filter(args)?;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let annotations = document.annotations().list(&filter);
    Ok(json!({
        "annotations": annotations,
        "count": annotations.len(),
        "pending": document.annotations().pending_count(),
    }))
}

fn read_get_annotation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let id = require_str(args, "annotation_id")?;
    let document = ctx.workspace.document(&ctx.doc_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id))
    })?;
    let annotation = document.annotations().get(&id)?;
    Ok(json!({
        "annotation": annotation,
        "history": document.annotations().history(&id),
    }))
}

/// 参数对象必须是 JSON 对象（工具层统一入口校验）。
const FRAMEWORK_PARAMS: [&str; 3] = ["doc_id", "actor", "session"];

/// 参数对象必须是 JSON 对象（工具层统一入口校验）。
pub fn validate_args(spec: &ToolSpec, args: &Value) -> Result<()> {
    let object = args_object(args)?;
    for key in object.keys() {
        if FRAMEWORK_PARAMS.contains(&key.as_str()) {
            continue;
        }
        if !spec.params.iter().any(|param| param.name == key) {
            let accepted: Vec<&str> = spec.params.iter().map(|param| param.name).collect();
            let mut detail = format!(
                "{} 不接受参数 {key}（拼写错误？）；可用参数：{}；框架级参数：{}",
                spec.name,
                if accepted.is_empty() {
                    "无".to_owned()
                } else {
                    accepted.join(", ")
                },
                FRAMEWORK_PARAMS.join(", ")
            );
            if spec.name == "batch" {
                let owners: Vec<&str> = tools_registry::ALL_TOOLS
                    .iter()
                    .filter(|other| other.name != spec.name)
                    .filter(|other| other.params.iter().any(|param| param.name == key))
                    .map(|other| other.name)
                    .take(4)
                    .collect();
                if !owners.is_empty() {
                    detail.push_str(&format!(
                        "；提示：{key} 是子工具参数（如 {} 接受该参数），请放在 calls 内各笔 arguments 里",
                        owners.join("、")
                    ));
                }
            }
            return Err(err_detail!(InvalidArgument, detail));
        }
    }
    for param in spec.params {
        let Some(value) = object.get(param.name) else {
            if param.required {
                return Err(missing(param.name));
            }
            continue;
        };
        if value.is_null() && !param.required {
            continue;
        }
        let matches = match param.kind {
            ParamKind::String => value.is_string(),
            ParamKind::Integer => {
                value.is_i64()
                    || value.is_u64()
                    || value.as_f64().is_some_and(|number| number.fract() == 0.0)
            }
            ParamKind::Number => value.is_number(),
            ParamKind::Boolean => value.is_boolean(),
            ParamKind::Object => value.is_object(),
            ParamKind::Array => value.is_array(),
            ParamKind::Any => true,
        };
        if !matches {
            return Err(err_detail!(InvalidArgument, format!("参数 {} 类型应为 {}，实际为 {}", param.name, param.kind.json_type(), json_type_name(value))));
        }
    }
    Ok(())
}

/// JSON 值的类型名（用于错误信息）。
fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// 工具统计（10.2 的暴露分层效果）。
pub fn profile_summary(registry: &ToolRegistry) -> Value {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for tool in registry.tools() {
        *counts.entry(tool.profile.as_str().to_owned()).or_insert(0) += 1;
    }
    json!({
        "profiles": registry.profiles().iter().map(|profile| profile.as_str()).collect::<Vec<_>>(),
        "count": registry.len(),
        "by_profile": counts,
    })
}

fn object_type_name(object_type: ObjectType) -> &'static str {
    match object_type {
        ObjectType::Stroke => "stroke",
        ObjectType::Shape => "shape",
        ObjectType::Text => "text",
        ObjectType::Adjustment => "adjustment",
        ObjectType::Filter => "filter",
        ObjectType::RasterPatch => "raster_patch",
        ObjectType::Retouch => "retouch",
        ObjectType::Liquify => "liquify",
        ObjectType::Instance => "instance",
        ObjectType::Group => "group",
        ObjectType::Path => "path",
    }
}

#[path = "tools_pathd.rs"]
mod tools_pathd;
use tools_pathd::*;
#[path = "tools_pathdata.rs"]
mod tools_pathdata;
use tools_pathdata::*;
#[path = "tools_mask.rs"]
mod tools_mask;
use tools_mask::*;
#[path = "tools_selection.rs"]
mod tools_selection;
use tools_selection::*;
#[path = "tools_bgfield.rs"]
mod tools_bgfield;
#[path = "tools_bitmap.rs"]
mod tools_bitmap;
use tools_bgfield::*;
use tools_bitmap::*;
#[path = "tools_io.rs"]
mod tools_io;
use tools_io::*;
#[path = "tools_timelapse.rs"]
mod tools_timelapse;
use tools_timelapse::*;
#[path = "tools_psd.rs"]
mod tools_psd;
use tools_psd::*;
#[path = "tools_smart.rs"]
mod tools_smart;
use tools_smart::*;
#[path = "tools_brush.rs"]
mod tools_brush;
use tools_brush::*;
#[path = "tools_study.rs"]
mod tools_study;
use tools_study::*;
#[path = "tools_registry.rs"]
mod tools_registry;
pub use tools_registry::{ALL_TOOLS, PHOTO_TOOLS, SVG_TOOLS};

#[path = "tools_examples.rs"]
mod tools_examples;
pub use tools_examples::TOOL_EXAMPLES;

#[path = "tools_short_summaries.rs"]
mod tools_short_summaries;
pub use tools_short_summaries::TOOL_SHORT_SUMMARIES;

#[path = "tools_effect.rs"]
mod tools_effect;
use tools_effect::*;
#[path = "tools_retouch.rs"]
mod tools_retouch;
use tools_retouch::*;
#[path = "tools_auto.rs"]
mod tools_auto;
use tools_auto::*;
#[path = "presets.rs"]
mod presets;
pub use presets::box_downsample;
use presets::*;
#[path = "tools_read.rs"]
mod tools_read;
use tools_read::*;
#[path = "tools_vector.rs"]
mod tools_vector;
use tools_vector::*;
#[path = "tools_bake.rs"]
mod tools_bake;
use tools_bake::*;
#[path = "tools_autobake.rs"]
mod tools_autobake;
use tools_autobake::*;

/// **★ 实际渲染后端的标签 ✗ ★**（**第 500 轮 ✓）
#[must_use]
pub(super) fn backend_label() -> &'static str {
    match yanshi_render::last_backend() {
        yanshi_render::Backend::Gpu => "gpu",
        _ => "cpu",
    }
}

/// **★ `max_channel_delta` 为 `null` 时的说明 ✗ ★**（**第 500 轮 ✓）
#[must_use]
pub(super) fn delta_note() -> &'static str {
    if backend_label() == "gpu" {
        "纯 GPU 路不做运行时核对（用户裁定：纯路线不混用）⇒ 未比对；逐位一致由判据 tool-gpu-pure-parity.mjs 离线证明"
    } else {
        "本次走纯 CPU 路 ⇒ 没有可比的两条路；逐位一致由判据 tool-gpu-pure-parity.mjs 离线证明"
    }
}

#[path = "tools_geometry.rs"]
mod tools_geometry;
use tools_geometry::*;

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tools_tests;

#[cfg(test)]
mod dot_phase_tests {
    use super::dot_phase;

    /// **⇒ 同坐标 ⇒ 同相位**（可重放 ✓ 与 `path_guide`／`style` 那套确定性纪律一致 ✓）。
    #[test]
    fn phase_is_deterministic() {
        assert_eq!(dot_phase(200.0, 100.0), dot_phase(200.0, 100.0));
    }

    /// **⇒ 坐标再大，相位也不能**塌成一片** ✅（第 1126 轮）：
    #[test]
    fn huge_coordinates_do_not_collapse_the_phase() {
        let a = dot_phase(1.0e12, 1.0e12);
        let b = dot_phase(1.0e12 + 1.0, 1.0e12);
        assert_ne!(a, b, "超大坐标下相位塌成同一个值 ⇒ 点彩会显整齐 ✗");
        assert!((0.0..std::f64::consts::TAU).contains(&a));
        assert!((0.0..std::f64::consts::TAU).contains(&b));
    }
}
