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
macro_rules! bail_invalid {
    ($($arg:tt)*) => { return Err(crate::tools::err_detail!(InvalidArgument, format!($($arg)*))); };
}
pub(crate) use bail_invalid;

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
                return Err(err_detail!(
                    InvalidArgument,
                    format!("未知 profile {other}")
                ))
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
            return Err(err_detail!(
                InvalidArgument,
                "--profile 不能为空 ⇒ 例如 core 或 all"
            ));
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
    /// 本次工具调用起始时刻（用于 `wait_budget_ms` 真实预算控制）。
    call_started: std::time::Instant,
    /// HTTP 入口在全局锁外预拉取的外部 URL 结果（避免持锁等待网络 IO）。
    prefetched_url: Option<(String, crate::file_source::FetchedUrl)>,
    /// 当前会话启用的工具组（由 `ToolRegistry::call` 注入，供 `batch` 遵循当前 profile 而不是硬编码 full）。
    active_profiles: Option<Vec<Profile>>,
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
            call_started: std::time::Instant::now(),
            prefetched_url: None,
            active_profiles: None,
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

    /// 挂载在锁外预拉取的 URL 结果（供 `put_blob` 直接消费）。
    pub fn with_prefetched_url(
        mut self,
        url: impl Into<String>,
        fetched: crate::file_source::FetchedUrl,
    ) -> Self {
        self.prefetched_url = Some((url.into(), fetched));
        self
    }

    /// 取出与指定 URL 匹配的预拉取结果。
    pub(crate) fn take_prefetched_url(
        &mut self,
        url: &str,
    ) -> Option<crate::file_source::FetchedUrl> {
        if self
            .prefetched_url
            .as_ref()
            .is_some_and(|(cached_url, _)| cached_url == url)
        {
            self.prefetched_url.take().map(|(_, fetched)| fetched)
        } else {
            None
        }
    }

    /// 检查是否仍在 `wait_budget_ms` 同步等待预算内。
    pub(crate) fn within_wait_budget(&self) -> bool {
        self.wait_budget_ms > 0
            && (self.call_started.elapsed().as_millis() as u64) < self.wait_budget_ms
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

fn parse_profile(text: &str) -> std::result::Result<Profile, String> {
    Profile::parse(text).map_err(|_| format!("tools/list 的 profile 未知：{text}"))
}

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
        let name = resolve_tool_alias(name);
        ctx.active_profiles = Some(self.profiles.iter().copied().collect());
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
        if spec.mutating && ctx.workspace.is_read_only() {
            return error_response(&err_detail!(
                PermissionDenied,
                format!("工作区处于只读模式（--read-only）⇒ 拒绝调用写入工具 {name}")
            ));
        }
        if spec.mutating && !ctx.role.can_edit() {
            return error_response(&err_detail!(
                PermissionDenied,
                format!(
                    "该 token 的角色是 {}，不允许调用会改动文档的工具 {name}（读类工具不受限）",
                    ctx.role.as_str()
                )
            ));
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
        crate::diagnostics::record_tool_result(&ctx.doc_id, name, &response);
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

fn ms_per_stroke_avg(total_ms: f64, strokes: u64) -> f64 {
    if strokes == 0 {
        0.0
    } else {
        (total_ms / strokes as f64 * 1000.0).round() / 1000.0
    }
}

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

fn resolve_tool_alias(name: &str) -> &str {
    match name {
        "undo" => "undo_last",
        "redo" => "redo_last",
        other => other,
    }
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
    for (fw_name, fw_desc) in [
        ("doc_id", "框架级可选参数：目标文档 id（缺省当前会话文档）"),
        (
            "actor",
            "框架级可选参数：操作者标识（由框架或令牌默认填充）",
        ),
        ("session", "框架级可选参数：会话标识（由框架默认填充）"),
    ] {
        properties
            .entry(fw_name.to_owned())
            .or_insert_with(|| json!({"type": "string", "description": fw_desc}));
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

fn short_summary(name: &str) -> Option<&'static str> {
    TOOL_SHORT_SUMMARIES
        .iter()
        .find(|(tool, _)| *tool == name)
        .map(|(_, summary)| *summary)
}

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
    args.as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "工具参数必须是 JSON 对象"))
}

fn require_array(args: &Value, key: &str) -> Result<Vec<Value>> {
    args.get(key)
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| err_detail!(InvalidArgument, format!("缺少必需参数 {key}（应为数组）")))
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

pub(super) const RETURN_IMAGE_DEFAULT_MAX_PX: u64 = 512;
pub(super) const RETURN_IMAGE_MAX_PX_CAP: u64 = 8192;

pub(super) fn wants_return_image(args: &Value) -> bool {
    optional_bool(args, "return_image").unwrap_or(false)
        || optional_bool(args, "include_image").unwrap_or(false)
}

pub(super) fn explicit_max_px(args: &Value) -> Result<Option<u64>> {
    Ok(optional_count(args, "max_px")?.map(|value| value.clamp(1, RETURN_IMAGE_MAX_PX_CAP)))
}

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

fn validate_shape_geometry(data: &Value) -> Result<()> {
    let geometry = data.get("geometry").ok_or_else(|| {
        err_detail!(InvalidArgument, "形状缺少 geometry ✓：应形如 {\"kind\":\"rect\",\"bbox\":{\"x\":0,\"y\":0,\"w\":40,\"h\":30}}")
    })?;
    let geometry = geometry.as_object().ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "geometry 必须是对象 ✓（含 kind 与其尺寸字段）"
        )
    })?;
    let kind = geometry
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                "geometry 缺少 kind ✓：可用 rect / ellipse / polygon / path"
            )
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
                bail_invalid!("{kind} 形状需要 geometry.bbox ✓，形如 {{\"x\":0,\"y\":0,\"w\":40,\"h\":30}} 或 [0,0,40,30]");
            };
            if !(w > 0.0 && h > 0.0) {
                bail_invalid!("{kind} 形状的 bbox 宽高必须大于 0 ✓（实测 w={w}、h={h}）");
            }
        }
        "polygon" => {
            let count = geometry
                .get("points")
                .and_then(Value::as_array)
                .map(|points| points.len())
                .unwrap_or(0);
            if count < 3 {
                bail_invalid!(
                    "{kind} 形状需要 geometry.points ✓（至少 3 个 [x,y] 点，实测 {count} 个）"
                );
            }
        }
        "path" => {
            if let Some(d_value) = geometry.get("d") {
                if geometry.get("subpaths").is_some() {
                    return Err(err_detail!(
                        InvalidArgument,
                        "path 几何的 d 与 subpaths 只能给一个（二选一）".to_owned()
                    ));
                }
                let Some(d_str) = d_value.as_str() else {
                    return Err(err_detail!(
                        InvalidArgument,
                        "path 几何的 d 必须是字符串".to_owned()
                    ));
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
                    bail_invalid!("path 几何非法：{reason}");
                }
                return Ok(());
            }
            let geometry_value = Value::Object(geometry.clone());
            if let Err(reason) = yanshi_render::object::parse_path_subpaths(&geometry_value) {
                bail_invalid!("path 几何非法：{reason}");
            }
        }
        other => {
            bail_invalid!("未知的形状 kind：{other} ✓（可用 rect / ellipse / polygon / path）");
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
                bail_invalid!("data.{key} {message}");
            }
        }
    }
    Ok(())
}

fn missing(key: &str) -> YanshiError {
    err_detail!(InvalidArgument, format!("缺少必填参数 {key}"))
}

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
    Err(err_detail!(
        InvalidArgument,
        "region 必须是 {x,y,w,h} 或 [x,y,w,h]"
    ))
}

pub(crate) fn push_warning(value: &mut Value, note: impl Into<String>) {
    let note = json!(note.into());
    match value.get_mut("warnings") {
        Some(Value::Array(items)) => items.push(note),
        _ => value["warnings"] = json!([note]),
    }
}

pub(crate) fn open_doc<'a>(ctx: &'a ToolContext<'_>) -> Result<&'a crate::document::Document> {
    ctx.workspace
        .document(&ctx.doc_id)
        .ok_or_else(|| err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id)))
}

fn document_state(ctx: &mut ToolContext<'_>) -> Result<DocumentState> {
    ctx.workspace
        .document_mut(&ctx.doc_id)
        .map(|document| document.state().clone())
}

fn atom_cannot_change_pixels(kind: yanshi_core::atom::AtomKind) -> bool {
    use yanshi_core::atom::AtomKind;
    matches!(
        kind,
        AtomKind::CreateLayer | AtomKind::CreateCheckpoint | AtomKind::Comment | AtomKind::Suggest
    )
}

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
    let mut budget_warnings: Vec<Value> = Vec::new();
    let mut budget_ok = ctx.within_wait_budget();
    if ctx.wait_for_render && caller_render_wanted && !budget_ok {
        budget_warnings.push(json!({
            "kind": "raster_pending",
            "message": format!("wait_budget_ms={} 预算已耗尽，跳过同步渲染等待并降级为 raster_pending", ctx.wait_budget_ms)
        }));
    }
    if ctx.wait_for_render && caller_render_wanted && budget_ok {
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

    budget_ok = ctx.within_wait_budget();
    let mut job_status = None;
    if let Some(job_id) = &result.job_id {
        if ctx.wait_for_render && (caller_render_done || budget_ok) {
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
    if ctx.preview && ctx.wait_for_render && budget_ok && !ctx.silent && preview.is_none() {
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
        budget_warnings,
    ))
}

fn region_of(result: &CommitResult) -> Option<Bbox> {
    result
        .dirty_bbox
        .map(|b| Bbox::new(b[0], b[1], b[2].max(1.0), b[3].max(1.0)))
}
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
        "list_tokens" => read_list_tokens(ctx),
        "issue_token" => write_issue_token(ctx, args),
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
        other => Err(err_detail!(
            InvalidArgument,
            format!("工具 {other} 尚未实现")
        )),
    }
}

pub(crate) fn parse_color_space_arg(
    args: &Value,
) -> Result<Option<yanshi_render::color::ColorSpace>> {
    color_space_from_value(args.get("color_space"))
}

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

pub(crate) fn object_color_is_byte_domain(map: &serde_json::Map<String, Value>) -> bool {
    map.iter().any(|(key, value)| {
        matches!(key.as_str(), "r" | "g" | "b" | "a")
            && value.as_f64().is_some_and(|number| number > 1.0)
    })
}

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

fn brush_color_to_hsv_with_space(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Result<(f32, f32, f32)> {
    let bytes = brush_color_to_srgb_bytes_with_space(value, space)?;
    Ok(yanshi_render::color::rgb_to_hsv(
        bytes[0], bytes[1], bytes[2],
    ))
}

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

fn brush_color_to_srgb_bytes_with_space(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Result<[u8; 3]> {
    let rgba =
        yanshi_render::color::parse_spec_color_with_space(value, space).ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                yanshi_render::color::color_error(value)
                    .unwrap_or_else(|| "颜色格式非法".to_owned())
            )
        })?;
    Ok([
        yanshi_render::color::linear_to_byte_exact(rgba[0]),
        yanshi_render::color::linear_to_byte_exact(rgba[1]),
        yanshi_render::color::linear_to_byte_exact(rgba[2]),
    ])
}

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

static STAMP_DAB_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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

fn prime_stroke_total_length(state: &mut hokusai::BrushState, points: &[(f64, f64, f64)]) {
    state.stroke_total_length = yanshi_core::stroke_length::total_length(points);
}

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

pub(crate) fn origin_of(kind: AtomKind, payload: &Value) -> &'static str {
    if payload
        .get("source")
        .and_then(|source| source.get("brush"))
        .and_then(Value::as_str)
        .is_some()
        || kind == AtomKind::DrawStroke
        || (kind == AtomKind::ImportImage && payload.get("bitmap").is_none())
    {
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
            return Err(err_detail!(
                ReferenceNotFound,
                format!(
                    "找不到 brush「{name}」⇒ {hint}（名字可省 .myb、大小写不敏感 ✓；共 {} 支）",
                    names.len()
                )
            ));
        }
    };
    let json_text = std::fs::read_to_string(&path).map_err(|error| {
        err_detail!(
            ReferenceNotFound,
            format!("读不到笔刷 {}：{error}", path.display())
        )
    })?;
    let brush: hokusai::Brush = hokusai::myb::from_str(&json_text).map_err(|error| {
        err_detail!(
            InvalidArgument,
            format!("{} 不是能解析的 .myb：{error}", path.display())
        )
    })?;
    Ok((name, brush))
}

pub(crate) fn brush_source_is_replayable(workspace: &Workspace, source: &Value) -> bool {
    brush_source_replay_rejection(workspace, source).is_none()
}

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

pub(crate) fn replay_brush_paint(ctx: &mut ToolContext<'_>, source: &Value) -> Result<BrushPaint> {
    let brush = source
        .get("brush")
        .and_then(Value::as_str)
        .ok_or_else(|| err_detail!(InvalidArgument, "source 里没有 brush ⇒ 不能重放".to_owned()))?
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
                err_detail!(
                    InvalidArgument,
                    format!("source 里的 color_mixing 非法：{name}")
                )
            })?
        }
        Some(_) => {
            return Err(err_detail!(
                InvalidArgument,
                "source 里的 color_mixing 必须是字符串".to_owned()
            ));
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

const BRUSH_PARAM_GLOSS_PENDING: &str = "（语义待补）";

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

fn alias_scale(group_key: &str, name: &str) -> f32 {
    match (group_key, name) {
        ("color_variance", _) => 0.2,
        _ => 1.0,
    }
}

fn apply_brush_params(brush: &mut hokusai::Brush, params: &Value) -> Result<usize> {
    let object = params
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "brush_params 必须是对象：{规范名: 数值}"))?;
    let mut applied = 0usize;
    for (key, value) in object {
        let number = value
            .as_f64()
            .ok_or_else(|| err_detail!(InvalidArgument, format!("brush_params.{key} 必须是数值")))?
            as f32;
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
                bail_invalid!("brush_params 里没有「{key}」这个规范名（`.myb` 字段名）⇒ 相近的有：{}；完整清单见 list_brushes 的 params", hints.join("、"));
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
                bail_invalid!("edge 只接受 hard/soft/lost，得到 \"{other}\"（可用值：hard=硬边、soft=羽化边、lost=消失边）");
            }
            None => {
                bail_invalid!(
                    "edge 必须是字符串（hard/soft/lost），得到 {}",
                    match edge {
                        Value::Null => "null",
                        Value::Bool(_) => "布尔",
                        Value::Number(_) => "数字",
                        Value::Array(_) => "数组",
                        Value::Object(_) => "对象",
                        _ => "文本",
                    }
                );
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
        return Err(err_detail!(
            InvalidArgument,
            "precompute_clip_mask 暂不支持 combined（走慢路径）".to_owned()
        ));
    }
    let state = document_state(ctx)?;
    let sel_id = if selection_id == "latest" {
        let mut ordered: Vec<(&String, &yanshi_core::Selection)> = state
            .selections
            .iter()
            .filter(|(_, s)| !s.is_deleted())
            .collect();
        ordered.sort_by(|a, b| a.1.created_by.as_str().cmp(b.1.created_by.as_str()));
        ordered
            .last()
            .map(|(k, _)| (*k).clone())
            .ok_or_else(|| err_detail!(ReferenceNotFound, "没有可预热的选区".to_owned()))?
    } else {
        selection_id.to_owned()
    };
    let sel = state
        .selections
        .get(&sel_id)
        .ok_or_else(|| err_detail!(ReferenceNotFound, format!("选区 {sel_id} 不存在")))?;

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

fn parse_prim_shape(v: &Value, tool: &str) -> Result<PrimShape> {
    if v.get("geometry").is_some() || v.get("bbox").is_some() {
        bail_invalid!("{tool} 的 `shape` 用的是**平铺**形式：{{\"type\":\"rect\",\"x\":…,\"y\":…,\"w\":…,\"h\":…}} ／ {{\"type\":\"circle\",\"x\":…,\"y\":…,\"r\":…}} ／ {{\"type\":\"polygon\",\"points\":[[x,y],…]}} ✓ （`kind` 可以与 `type` 互换 ✓，但**不要**用 `bbox`／`geometry` ✗），而这次收到的是 `draw_shape.geometry` 那一套 ⇒ **不猜、不兜底成 (0,0,100,100)**（那会擦错地方还回 `ok:true` ✗）");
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
                bail_invalid!("「{tool}」shape 的 d 与 subpaths 只能给一个（二选一）");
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
                    bail_invalid!("「{tool}」type=path 的 shape 必须给 d（SVG path 字符串）或 subpaths（结构化子路径）之一");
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
            bail_invalid!(
                "参数 {} 类型应为 {}，实际为 {}",
                param.name,
                param.kind.json_type(),
                json_type_name(value)
            );
        }
    }
    Ok(())
}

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

#[must_use]
pub(super) fn backend_label() -> &'static str {
    match yanshi_render::last_backend() {
        yanshi_render::Backend::Gpu => "gpu",
        _ => "cpu",
    }
}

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

#[path = "tools_tokens.rs"]
mod tools_tokens;
use tools_tokens::{read_list_tokens, write_issue_token, write_revoke_token};

#[path = "tools_export_guard.rs"]
mod tools_export_guard;
use tools_export_guard::{
    export_result_lookup, export_result_remember, guarded_output_path, ExportResultKey,
};
pub(crate) use tools_export_guard::{export_root_for, DeleteTargetOnFailure};

#[path = "tools_package.rs"]
mod tools_package;
use tools_package::{
    write_delete_document, write_import_project, write_release_document, write_reopen_document,
    write_verify_package,
};

#[path = "tools_annotations.rs"]
mod tools_annotations;
use tools_annotations::{
    read_get_annotation, read_list_annotations, write_create_annotation, write_delete_annotation,
    write_resolve_annotation, write_update_annotation,
};

#[path = "tools_draw.rs"]
mod tools_draw;
use tools_draw::*;

#[path = "tools_object_ops.rs"]
mod tools_object_ops;
use tools_object_ops::*;

#[path = "tools_medium_strokes.rs"]
mod tools_medium_strokes;
use tools_medium_strokes::*;

#[path = "tools_query.rs"]
mod tools_query;
use tools_query::*;

#[path = "tools_shapes.rs"]
mod tools_shapes;
use tools_shapes::*;

#[path = "tools_assets.rs"]
mod tools_assets;
use tools_assets::*;

#[path = "tools_batch.rs"]
mod tools_batch;
use tools_batch::*;

#[path = "tools_layers.rs"]
mod tools_layers;
use tools_layers::*;

#[path = "tools_history.rs"]
mod tools_history;
use tools_history::*;

#[path = "tools_brush_config.rs"]
mod tools_brush_config;
use tools_brush_config::*;

#[path = "tools_effects_ops.rs"]
mod tools_effects_ops;
use tools_effects_ops::*;

#[path = "tools_groups.rs"]
mod tools_groups;
use tools_groups::{
    compose_transforms, normalize_dir, point_xy, read_get_dependency_graph,
    read_get_resolved_state, write_add_to_group, write_create_group, write_create_instance,
    write_detach_instance, write_link_to_master, write_remove_from_group,
    write_set_group_transform, write_update_override, write_update_sync_policy,
};

#[path = "tools_suggestions.rs"]
mod tools_suggestions;
use tools_suggestions::{
    read_preview_suggestion, scopes_conflict, suggestion_scope, write_accept_suggestion,
    write_accept_suggestions, write_reject_suggestion, write_reject_suggestions, write_suggest,
    SuggestScope,
};

#[path = "tools_surfaces.rs"]
mod tools_surfaces;
use tools_surfaces::{
    parse_color_arg, parse_colour_value, write_gradient_blend, write_gradient_fill,
    write_list_palette_colors, write_rebackground, write_save_palette, write_texture_background,
    write_toned_ground,
};

#[path = "tools_attempts.rs"]
mod tools_attempts;
#[cfg(test)]
use tools_attempts::{
    cleanup_attempt_dirs_older_than, evict_attempts_over_cap, prune_attempt_log, AttemptRecord,
    ATTEMPT_RETENTION_SECS,
};
use tools_attempts::{
    read_list_attempts, write_commit_batch, write_commit_stroke, write_discard_stroke,
    write_try_batch, write_try_stroke,
};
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

#[cfg(test)]
mod audit_security_regression_tests {
    use super::*;
    use crate::{DocumentSettings, NewDocument, Workspace};

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "yanshi-audit-reg-{tag}-{}",
            yanshi_core::Ulid::new().encode()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn p0_1_smart_sample_rejects_outside_root_path() {
        let root = temp_root("p0_1");
        let mut ws = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
        ws.create_document(NewDocument::new("doc1", 64, 64), "human:1", "s1")
            .unwrap();
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "doc1", "human:1", "s1");
        let _ = registry.call(
            &mut ctx,
            "create_layer",
            &json!({"layer_id": "L1", "name": "L1"}),
        );
        let res = registry.call(
            &mut ctx,
            "smart_sample",
            &json!({
                "ref": "/etc/passwd",
                "layer_id": "L1",
                "shape": {"kind": "rect", "x": 0, "y": 0, "w": 32, "h": 32}
            }),
        );
        assert_eq!(res["ok"], json!(false), "should reject /etc/passwd: {res}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn p0_2_verify_and_import_package_reject_outside_root_path() {
        let root = temp_root("p0_2");
        let mut ws = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
        ws.create_document(NewDocument::new("doc1", 64, 64), "human:1", "s1")
            .unwrap();
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "doc1", "human:1", "s1");
        let v_res = registry.call(&mut ctx, "verify_package", &json!({"path": "/etc/passwd"}));
        assert_eq!(
            v_res["ok"],
            json!(false),
            "verify_package must reject /etc/passwd: {v_res}"
        );
        let i_res = registry.call(&mut ctx, "import_project", &json!({"path": "/etc/passwd"}));
        assert_eq!(
            i_res["ok"],
            json!(false),
            "import_project must reject /etc/passwd: {i_res}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn p0_3_read_only_workspace_blocks_mutations_and_disk_exports_without_dirtying_memory() {
        let root = temp_root("p0_3");
        {
            let mut rw = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
            rw.create_document(NewDocument::new("doc1", 64, 64), "human:1", "s1")
                .unwrap();
        }
        let mut ro =
            Workspace::with_read_only_file_store(&root, DocumentSettings::default()).unwrap();
        let head_before = ro.open_document("doc1").unwrap().head_seq();
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ro, "doc1", "human:1", "s1");
        let add_res = registry.call(
            &mut ctx,
            "create_layer",
            &json!({"layer_id": "L1", "name": "L1"}),
        );
        assert_eq!(add_res["ok"], json!(false));
        assert_eq!(add_res["error_code"], json!("permission_denied"));
        let export_path = root.join("exports").join("out.png");
        let exp_res = registry.call(
            &mut ctx,
            "export_png",
            &json!({"path": export_path.display().to_string()}),
        );
        assert_eq!(exp_res["ok"], json!(false));
        assert_eq!(exp_res["error_code"], json!("permission_denied"));
        assert!(!export_path.exists());
        assert_eq!(ro.document("doc1").unwrap().head_seq(), head_before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn p0_5_diagnostics_tool_ring_isolates_documents() {
        crate::diagnostics::clear_tool_results();
        crate::diagnostics::record_tool_result("doc_a", "add_layer", &json!({"ok": true}));
        crate::diagnostics::record_tool_result("doc_b", "brush_stroke", &json!({"ok": true}));
        let a = crate::diagnostics::recent_tool_results_for_doc("doc_a");
        let b = crate::diagnostics::recent_tool_results_for_doc("doc_b");
        assert!(a.iter().all(|v| v["tool"] == "add_layer"));
        assert!(b.iter().all(|v| v["tool"] == "brush_stroke"));
    }

    #[cfg(unix)]
    #[test]
    fn p0_6_guarded_output_path_blocks_symlink_escape() {
        let root = temp_root("p0_6");
        let outside = temp_root("p0_6_outside");
        let exports = root.join("exports");
        std::fs::create_dir_all(&exports).unwrap();
        let link = exports.join("escape");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let mut ws = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
        let ctx = ToolContext::new(&mut ws, "doc1", "human:1", "s1");
        let err = guarded_output_path(&ctx, "escape/evil.png").unwrap_err();
        assert_eq!(err.code, ErrorCode::PreconditionFailed);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
