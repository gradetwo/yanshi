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
    /// 核心层：默认注册（167 个）。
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
        let history_target = if matches!(kind, AtomKind::Revert | AtomKind::Reapply) {
            atom.payload
                .get("target")
                .or_else(|| atom.payload.get("atom_id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        } else {
            None
        };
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
        if let Some(target_id) = history_target {
            if let Some(doc) = self.workspace.document(&self.doc_id) {
                if let Some(target_seq) = doc
                    .log()
                    .atoms()
                    .iter()
                    .find(|a| a.id == target_id)
                    .map(|a| a.seq)
                {
                    match kind {
                        AtomKind::Revert => {
                            rollback_wetness_to_seq(&self.doc_id, target_seq.saturating_sub(1));
                            rollback_ink_dip_to_seq(&self.doc_id, target_seq.saturating_sub(1));
                        }
                        AtomKind::Reapply => {
                            restore_wetness_to_seq(&self.doc_id, target_seq);
                            restore_ink_dip_to_seq(&self.doc_id, target_seq);
                        }
                        _ => {}
                    }
                }
            }
        }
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
    /// 核心层（默认注册，167 个）。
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
        let has_side_effects = spec.mutating
            || matches!(
                spec.name,
                "collect_garbage"
                    | "put_blob"
                    | "save_palette"
                    | "import_asset"
                    | "begin_transaction"
                    | "commit_transaction"
                    | "rollback_transaction"
                    | "discard_stroke"
                    | "export_book_pngs"
                    | "export_png"
                    | "export_svg"
                    | "export_project"
            );
        if has_side_effects && ctx.workspace.is_read_only() {
            return error_response(&err_detail!(
                PermissionDenied,
                format!("工作区处于只读模式（--read-only）⇒ 拒绝调用有副作用的工具 {name}")
            ));
        }
        if has_side_effects && !ctx.role.can_edit() {
            return error_response(&err_detail!(
                PermissionDenied,
                format!(
                    "该 token 的角色是 {}，不允许调用会改动文档或产生副作用的工具 {name}（读类工具不受限）",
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
        let outcome = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            dispatch(spec, ctx, args)
        })) {
            Ok(res) => res,
            Err(_) => Err(err_detail!(
                PreconditionFailed,
                format!("工具 {name} 执行发生内部异常，已拦截以保护工作区状态")
            )),
        };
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
            crate::diagnostics::log_line_for_doc(
                &ctx.doc_id,
                format!("tool {name} 失败：{code} {detail}"),
            );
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
    // new_document's doc_id names the canvas to create, not an existing
    // document to access: creating a fresh document must not need an owner
    // token. Opening/resetting an existing cross-document target is scope
    // checked inside write_new_document.
    if !matches!(spec.name, "new_document" | "export_project" | "export_png") {
        if let Some(target_doc) = args.get("doc_id").and_then(Value::as_str) {
            if !target_doc.is_empty() {
                crate::ensure_doc_scope(&ctx.doc_id, ctx.role, target_doc)?;
            }
        }
    }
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
            let dir = args
                .get("data")
                .and_then(|data| data.get("direction"))
                .and_then(Value::as_str)
                .or_else(|| args.get("direction").and_then(Value::as_str))
                .unwrap_or("horizontal");
            if matches!(dir, "vertical_rl" | "vertical" | "竖排") {
                write_draw_vertical_text(ctx, args)
            } else {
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
        }
        "wash_region" => write_wash_region(ctx, args),
        "stamp_seal" => write_stamp_seal(ctx, args),
        "chinese_mount" => write_chinese_mount(ctx, args),
        "dip_ink" => write_dip_ink(ctx, args),
        "apply_alum" => write_apply_alum(ctx, args),
        "analyze_ink_structure" => read_analyze_ink_structure(ctx, args),
        "query_wetness_window" => read_query_wetness_window(ctx, args),
        "advance_drying" => write_advance_drying(ctx, args),
        "ink_wash_patch" => write_ink_wash_patch(ctx, args),
        "layout_calligraphy_sheet" => read_layout_calligraphy_sheet(ctx, args),
        "plan_calligraphy_strokes" => read_plan_calligraphy_strokes(ctx, args),
        "plan_xieyi_strokes" => read_plan_xieyi_strokes(ctx, args),
        "fit_xieyi_region_strokes" => read_fit_xieyi_region_strokes(ctx, args),
        "fit_delta_strokes" => read_fit_delta_strokes(ctx, args),
        "plan_wash_strokes" => read_plan_wash_strokes(ctx, args),
        "plan_rock_cun" => read_plan_rock_cun(ctx, args),
        "evaluate_stroke_candidates" => read_evaluate_stroke_candidates(ctx, args),
        "write_calligraphy" => write_calligraphy(ctx, args),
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
        "observe_dirty" => read_observe_dirty(ctx, args),
        "observe_region" => read_observe_region(ctx, args),
        "locate_dirty_atoms" => read_locate_dirty_atoms(ctx, args),
        "export_replay_package" => write_export_replay_package(ctx, args),
        "inspect_replay_package" => read_inspect_replay_package(ctx, args),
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
        "replay_jsonl" => write_replay_jsonl(ctx, args),
        "hatch_region" => write_hatch_region(ctx, args),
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
        "calibrate_brush" => read_calibrate_brush(ctx, args),
        "invert_reference_brushes" => read_invert_reference_brushes(ctx, args),
        "optimize_calligraphy_layout" => read_optimize_calligraphy_layout(ctx, args),
        "invert_km8_pigment" => read_invert_km8_pigment(ctx, args),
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
        "create_animation" => write_create_animation(ctx, args),
        "add_animation_track" => write_add_animation_track(ctx, args),
        "set_animation_keyframe" => write_set_animation_keyframe(ctx, args),
        "add_animation_ink_stroke" => write_add_animation_ink_stroke(ctx, args),
        "get_animation_state" => read_get_animation_state(ctx, args),
        "render_animation_frame" => read_render_animation_frame(ctx, args),
        "export_animation_video" => write_export_animation_video(ctx, args),
        "extract_painting_animation_assets" => write_extract_painting_animation_assets(ctx, args),
        "run_traditional_studio_qc" => read_run_traditional_studio_qc(ctx, args),
        "direct_animation_scene" => write_direct_animation_scene(ctx, args),
        "direct_tv_episode" => write_direct_tv_episode(ctx, args),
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
        "preview_canvas" => read_preview_canvas(ctx, args),
        "inspect_region" => read_inspect_region(ctx, args),
        "inspect_pixel_ops" => read_inspect_pixel_ops(ctx, args),
        "collect_diagnostics" => read_collect_diagnostics(ctx, args),
        other => Err(err_detail!(
            InvalidArgument,
            format!("工具 {other} 尚未实现")
        )),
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
#[path = "tools_animation.rs"]
mod tools_animation;
use tools_animation::*;
#[path = "tools_psd.rs"]
mod tools_psd;
use tools_psd::*;
#[path = "tools_smart.rs"]
mod tools_smart;
use tools_smart::*;
#[path = "tools_brush.rs"]
mod tools_brush;
use tools_brush::*;
#[path = "tools_chinese_ink.rs"]
mod tools_chinese_ink;
#[path = "tools_chinese_ink_ext.rs"]
mod tools_chinese_ink_ext;
use tools_chinese_ink::*;
use tools_chinese_ink_ext::*;
#[path = "tools_chinese_ink_v4.rs"]
mod tools_chinese_ink_v4;
use tools_chinese_ink_v4::*;
#[path = "tools_study.rs"]
mod tools_study;
use tools_study::*;
#[path = "tools_calibration.rs"]
mod tools_calibration;
use tools_calibration::*;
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
use tools_export_guard::{export_result_lookup, export_result_remember, ExportResultKey};
pub(crate) use tools_export_guard::{export_root_for, guarded_output_path, DeleteTargetOnFailure};

#[path = "tools_package.rs"]
mod tools_package;
use tools_package::{
    write_delete_document, write_import_project, write_release_document, write_reopen_document,
    write_verify_package,
};

#[path = "tools_annotations.rs"]
mod tools_annotations;
#[path = "tools_dirty_replay.rs"]
mod tools_dirty_replay;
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
pub use tools_query::nearest_tool_names;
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
use tools_dirty_replay::*;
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

#[path = "tools_brush_engine.rs"]
mod tools_brush_engine;
use tools_brush_engine::*;
pub use tools_brush_engine::{
    brush_reads_the_canvas, myb_text_reads_the_canvas, smooth_stroke_points, BRUSH_ALIASES,
};
pub(crate) use tools_brush_engine::{
    brush_source_is_replayable, payload_brush_source, payloads_replay_rejection,
    replay_brush_bitmap,
};

#[path = "tools_clip_and_field.rs"]
mod tools_clip_and_field;
use tools_clip_and_field::*;
pub use tools_clip_and_field::{
    clip_bbox_early_out, direction_field_from_coverage, parse_direction_field, parse_smart_shape,
    precompute_clip_mask, DirectionField, ParsedSmartShape,
};

#[path = "tools_validation.rs"]
mod tools_validation;
use tools_validation::*;
pub use tools_validation::{profile_summary, validate_args};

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
    fn editor_creates_new_document_but_cannot_open_existing_cross_document() {
        let root = temp_root("new_doc_scope");
        let mut ws = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
        ws.create_document(NewDocument::new("doc1", 64, 64), "human:1", "s1")
            .unwrap();
        ws.create_document(NewDocument::new("doc2", 64, 64), "human:1", "s1")
            .unwrap();
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "doc1", "human:1", "s1")
            .with_role(crate::token::Role::Editor);
        // Creating a fresh canvas from another document's session is allowed
        // and the receipt reports the session document and how to switch.
        let made = registry.call(
            &mut ctx,
            "new_document",
            &json!({"doc_id": "doc3", "width": 640, "height": 480}),
        );
        assert_eq!(made["ok"], json!(true), "new_document doc3: {made}");
        assert_eq!(made["width"], json!(640));
        assert_eq!(made["session_document"], json!("doc1"));
        assert!(made["next"]
            .as_str()
            .is_some_and(|next| next.contains("doc3")));
        assert!(made["default_layer"]
            .as_str()
            .is_some_and(|layer| !layer.is_empty()));
        // Opening an existing cross-document target still needs owner scope.
        let opened = registry.call(&mut ctx, "new_document", &json!({"doc_id": "doc2"}));
        assert_eq!(opened["ok"], json!(false), "open doc2: {opened}");
        assert_eq!(opened["error_code"], json!("permission_denied"));
        // A scope-rejected export must NOT delete a pre-existing file (prevents cross-doc/unauthorized file deletion).
        let stale = root.join("exports").join("stale.yanshi");
        std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
        std::fs::write(&stale, "old export").unwrap();
        let exported = registry.call(
            &mut ctx,
            "export_project",
            &json!({"path": stale.display().to_string(), "doc_id": "doc_nope"}),
        );
        assert_eq!(exported["ok"], json!(false), "export doc_nope: {exported}");
        assert!(
            stale.exists(),
            "scope-rejected export must preserve pre-existing target"
        );
        assert_eq!(std::fs::read_to_string(&stale).unwrap(), "old export");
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

    #[test]
    fn p0_n1_replay_jsonl_rejects_outside_root_and_unsafe_progress_file() {
        let root = temp_root("p0_n1");
        let mut ws = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
        ws.create_document(NewDocument::new("doc1", 64, 64), "human:1", "s1")
            .unwrap();
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "doc1", "human:1", "s1");

        // 1. 拒绝任意本地文件读
        let read_res = registry.call(&mut ctx, "replay_jsonl", &json!({"path": "/etc/passwd"}));
        assert_eq!(
            read_res["ok"],
            json!(false),
            "replay_jsonl must reject /etc/passwd: {read_res}"
        );

        // 2. 拒绝工作区外任意路径写 progress_file
        let valid_jsonl = root.join("ok.jsonl");
        std::fs::write(&valid_jsonl, "").unwrap();
        let write_res = registry.call(
            &mut ctx,
            "replay_jsonl",
            &json!({
                "path": valid_jsonl.display().to_string(),
                "progress_file": "../../etc/yanshi_evil_progress.json"
            }),
        );
        assert_eq!(
            write_res["ok"],
            json!(false),
            "replay_jsonl must reject escaped progress_file: {write_res}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn p1_n1_read_only_blocks_import_asset_and_in_memory_read_only_mode() {
        // 1. 磁盘只读模式拦截 import_asset / save_palette
        let root = temp_root("p1_n1");
        {
            let mut rw = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
            rw.create_document(NewDocument::new("doc1", 64, 64), "human:1", "s1")
                .unwrap();
        }
        let ro = Workspace::with_read_only_file_store(&root, DocumentSettings::default()).unwrap();
        let err = ro
            .import_asset("palette", "evil.gpl", b"GIMP Palette\n", true)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::PermissionDenied);

        // 2. 无 --root 的内存只读工作区同样报告 is_read_only() 并拦截写入
        let mut mem_ro = Workspace::in_memory(DocumentSettings::default()).with_read_only(true);
        assert!(mem_ro.is_read_only());
        mem_ro
            .create_document(NewDocument::new("doc1", 64, 64), "human:1", "s1")
            .unwrap();
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut mem_ro, "doc1", "human:1", "s1");
        let res = registry.call(
            &mut ctx,
            "create_layer",
            &json!({"layer_id": "L1", "name": "L1"}),
        );
        assert_eq!(res["ok"], json!(false));
        assert_eq!(res["error_code"], json!("permission_denied"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn p1_n2_cross_doc_scope_blocks_preview_inspect_and_timelapse() {
        let root = temp_root("p1_n2");
        let mut ws = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
        ws.create_document(NewDocument::new("doc_a", 64, 64), "human:1", "s1")
            .unwrap();
        ws.create_document(NewDocument::new("doc_b", 64, 64), "human:1", "s1")
            .unwrap();
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "doc_a", "human:1", "s1");
        ctx.role = crate::Role::Editor;

        let p_res = registry.call(&mut ctx, "preview_canvas", &json!({"doc_id": "doc_b"}));
        assert_eq!(
            p_res["ok"],
            json!(false),
            "preview_canvas cross-doc: {p_res}"
        );
        assert_eq!(p_res["error_code"], json!("permission_denied"));

        let i_res = registry.call(&mut ctx, "inspect_region", &json!({"doc_id": "doc_b"}));
        assert_eq!(
            i_res["ok"],
            json!(false),
            "inspect_region cross-doc: {i_res}"
        );
        assert_eq!(i_res["error_code"], json!("permission_denied"));

        let t_res = registry.call(
            &mut ctx,
            "export_timelapse",
            &json!({"doc_id": "doc_b", "path": "out.mp4"}),
        );
        assert_eq!(
            t_res["ok"],
            json!(false),
            "export_timelapse cross-doc: {t_res}"
        );
        assert_eq!(t_res["error_code"], json!("permission_denied"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn p2_n1_diagnostics_isolates_stderr_and_open_documents_for_non_owner() {
        let mut ws = Workspace::in_memory(DocumentSettings::default());
        ws.create_document(NewDocument::new("doc_a", 64, 64), "human:1", "s1")
            .unwrap();
        ws.create_document(NewDocument::new("doc_b", 64, 64), "human:1", "s1")
            .unwrap();
        crate::diagnostics::clear_logs();
        crate::diagnostics::log_line_for_doc("doc_a", "secret-alpha-line");
        crate::diagnostics::log_line_for_doc("doc_b", "secret-beta-line");
        crate::diagnostics::log_line("global-system-line");

        let bundle = crate::diagnostics::collect(
            &ws,
            &crate::diagnostics::DiagnosticsRequest {
                doc_id: "doc_a".to_owned(),
                facts: crate::diagnostics::SurfaceFacts::default(),
                limits: crate::diagnostics::Limits::default(),
                include_other_docs: false,
            },
        )
        .unwrap();
        let stderr = bundle
            .entries
            .iter()
            .find(|e| e.path == "stderr.log")
            .map(|e| String::from_utf8_lossy(&e.bytes).into_owned())
            .unwrap_or_default();
        assert!(stderr.contains("secret-alpha-line"));
        assert!(stderr.contains("global-system-line"));
        assert!(
            !stderr.contains("secret-beta-line"),
            "non-owner stderr leaked doc_b: {stderr}"
        );
        let doc_json: Value = serde_json::from_slice(
            &bundle
                .entries
                .iter()
                .find(|e| e.path == "document.json")
                .unwrap()
                .bytes,
        )
        .unwrap();
        let open_docs = doc_json["open_documents"].as_array().unwrap();
        assert_eq!(open_docs.len(), 1);
        assert_eq!(open_docs[0]["doc_id"], json!("doc_a"));
    }

    #[test]
    fn p2_n5_resolve_package_path_rejects_unrelated_temp_dir_file() {
        let root = temp_root("p2_n5_root");
        let other = temp_root("p2_n5_other");
        let pack = other.join("other.tar");
        std::fs::write(&pack, b"dummy").unwrap();
        let export_root = root.join("exports");
        std::fs::create_dir_all(&export_root).unwrap();
        let err = crate::file_source::resolve_package_path(
            &pack.display().to_string(),
            Some(&root),
            &export_root,
            1024 * 1024,
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn p2_n6_replay_jsonl_respects_max_lines_budget() {
        let root = temp_root("p2_n6");
        let mut ws = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
        ws.create_document(NewDocument::new("doc1", 64, 64), "human:1", "s1")
            .unwrap();
        let jsonl = root.join("many.jsonl");
        std::fs::write(
            &jsonl,
            concat!(
                r#"{"tool":"get_summary","arguments":{}}"#,
                "\n",
                r#"{"tool":"get_summary","arguments":{}}"#,
                "\n",
                r#"{"tool":"get_summary","arguments":{}}"#,
                "\n",
            ),
        )
        .unwrap();
        let registry = ToolRegistry::full();
        let mut ctx = ToolContext::new(&mut ws, "doc1", "human:1", "s1");
        let res = registry.call(
            &mut ctx,
            "replay_jsonl",
            &json!({"path": jsonl.display().to_string(), "max_lines": 2}),
        );
        assert_eq!(res["ok"], json!(true), "{res}");
        assert_eq!(res["executed"], json!(2));
        assert_eq!(res["truncated"], json!(true));
        let _ = std::fs::remove_dir_all(&root);
    }
}
