//! 文档级 capability token 与会话（设计文档 12.7）。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::fmt::Write as _;
use yanshi_core::{ActorId, Result, SessionId};

/// 令牌长度（十六进制字符数）：64 字符 = 256 bit。
pub const TOKEN_HEX_LEN: usize = 64;

/// **每个文档的令牌上限**（审计 P2-1）。
pub const MAX_TOKENS_PER_DOCUMENT: usize = 256;

/// 文档级 capability token。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CapabilityToken(String);

impl CapabilityToken {
    /// 生成新令牌：**256 bit 全部来自 OS CSPRNG** ✓（32 字节 ⇒ 64 位小写十六进制）。
    pub fn generate() -> Self {
        let mut bytes = [0u8; TOKEN_HEX_LEN / 2];
        getrandom::fill(&mut bytes)
            .unwrap_or_else(|error| panic!("OS 熵源不可用 ⇒ 拒绝签发 capability token：{error}"));
        let mut out = String::with_capacity(TOKEN_HEX_LEN);
        for byte in bytes {
            out.push_str(&format!("{byte:02x}"));
        }
        Self(out)
    }

    /// 字符串形式。
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 从字符串解析（长度与字符集校验）。
    pub fn parse(text: &str) -> Result<Self> {
        let valid = text.len() == TOKEN_HEX_LEN
            && text
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
        if !valid {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "capability token 必须是 64 位小写十六进制"
            ));
        }
        Ok(Self(text.to_owned()))
    }
}

impl fmt::Display for CapabilityToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 角色（Phase 5 细粒度权限；Phase 1 只区分“能改/只读”）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// 只读。
    Viewer,
    /// 可编辑。
    Editor,
    /// 拥有者：可跨 actor 撤销、管理令牌。
    Owner,
}

impl Role {
    /// 是否允许修改文档。
    pub const fn can_edit(self) -> bool {
        matches!(self, Self::Editor | Self::Owner)
    }

    /// 是否允许跨 actor revert（12.5）。
    pub const fn can_revert_others(self) -> bool {
        matches!(self, Self::Owner)
    }

    /// 字符串名。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Editor => "editor",
            Self::Owner => "owner",
        }
    }
}

/// **每文档令牌不许越界到别的文档** ✓（第 1440 轮审计 · **单一实现** ✓ ——
pub fn ensure_doc_scope(authorized: &str, role: Role, wanted: &str) -> Result<()> {
    if wanted == authorized || role == Role::Owner {
        return Ok(());
    }
    Err(crate::tools::err_detail!(PermissionDenied, format!("本 token 只授权文档「{authorized}」⇒ 跨文档查询／取消在飞操作需要 owner token（请求的是「{wanted}」，当前角色是 {}）", role.as_str() )))
}

/// 传输类型：决定鉴权豁免与推送通道分工（6.7 / 12.7）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    /// MCP stdio：本地进程，豁免鉴权，不做推送。
    Stdio,
    /// HTTP：无状态查询与提交，走 token。
    Http,
    /// WebSocket：实时推送，走 token。
    WebSocket,
    /// 进程内调用（测试、嵌入式使用）。
    InProcess,
}

impl TransportKind {
    /// stdio 与进程内调用豁免鉴权（12.7）。
    pub const fn is_local(self) -> bool {
        matches!(self, Self::Stdio | Self::InProcess)
    }

    /// 是否支持服务端推送（仅 WebSocket 服务 Web 客户端）。
    pub const fn supports_push(self) -> bool {
        matches!(self, Self::WebSocket)
    }
}

/// 认证主体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    /// 绑定的 actor（原子 `actor` 字段）。
    pub actor: ActorId,
    /// 角色。
    pub role: Role,
}

/// 已建立的会话。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// 会话 id。
    pub id: SessionId,
    /// 认证主体。
    pub principal: Principal,
    /// 传输类型。
    pub transport: TransportKind,
}

impl Session {
    /// 新建会话。
    pub fn new(id: impl Into<SessionId>, principal: Principal, transport: TransportKind) -> Self {
        Self {
            id: id.into(),
            principal,
            transport,
        }
    }

    /// actor。
    pub fn actor(&self) -> &str {
        &self.principal.actor
    }

    /// 是否允许修改。
    pub fn can_edit(&self) -> bool {
        self.principal.role.can_edit()
    }
}

pub(crate) fn token_digest(token: &str) -> String {
    let mut key = String::with_capacity(TOKEN_HEX_LEN);
    for byte in Sha256::digest(token.as_bytes()) {
        let _ = write!(key, "{byte:02x}");
    }
    key
}

/// 令牌管理器：一个文档一份 capability token 集合。
/// 从环境变量 `YANSHI_TOKEN_TTL_SECS` 读取默认令牌过期时长（毫秒）；未设置或 ≤ 0 表示永不过期。
pub fn default_token_ttl_ms() -> Option<i64> {
    std::env::var("YANSHI_TOKEN_TTL_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&secs| secs > 0)
        .map(|secs| secs.saturating_mul(1000))
}

#[derive(Debug, Clone)]
struct TokenEntry {
    principal: Principal,
    #[allow(dead_code)]
    issued_at: i64,
    expires_at: Option<i64>,
}

impl TokenEntry {
    fn is_expired_at(&self, now_ms: i64) -> bool {
        self.expires_at.is_some_and(|exp| now_ms >= exp)
    }
}

/// 令牌摘要（供 `list_tokens` 返回，绝不包含明文 secret）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenSummary {
    /// 令牌摘要标识（SHA-256 十六进制，可传给 `revoke_token(token_id=...)`）。
    pub token_id: String,
    /// 绑定 actor。
    pub actor: ActorId,
    /// 角色。
    pub role: Role,
    /// 签发时间戳（Unix 毫秒）。
    pub issued_at: i64,
    /// 过期时间戳（Unix 毫秒，`None` 表示永不过期）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    /// 当前是否已过期。
    pub expired: bool,
}

/// 令牌管理器：一个文档一份 capability token 集合。
#[derive(Debug, Default)]
pub struct TokenAuthority {
    tokens: BTreeMap<String, TokenEntry>,
    /// **签发顺序** ✓（`BTreeMap` 按摘要排序，给不出「最早」✗）⇒ 淘汰 FIFO 要单独记 ✓。
    order: VecDeque<String>,
}

impl TokenAuthority {
    /// 空管理器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 发放令牌（若配置了 `YANSHI_TOKEN_TTL_SECS` 则自动带过期时间）；返回 `(令牌, 被淘汰的旧令牌数)` ✓（审计 P2-1）。
    pub fn issue(&mut self, actor: impl Into<ActorId>, role: Role) -> (CapabilityToken, usize) {
        self.issue_with_ttl(actor, role, default_token_ttl_ms())
    }

    /// 发放带显式 TTL（毫秒）的令牌；`ttl_ms = None` 表示永不过期。
    pub fn issue_with_ttl(
        &mut self,
        actor: impl Into<ActorId>,
        role: Role,
        ttl_ms: Option<i64>,
    ) -> (CapabilityToken, usize) {
        let token = CapabilityToken::generate();
        let now = yanshi_core::now_ms();
        self.insert_entry(
            token_digest(token.as_str()),
            TokenEntry {
                principal: Principal {
                    actor: actor.into(),
                    role,
                },
                issued_at: now,
                expires_at: ttl_ms.map(|ttl| now.saturating_add(ttl)),
            },
        );
        let evicted = self.trim_to_cap();
        (token, evicted)
    }

    /// 插入一条（新签发或从盘上恢复）；**只在首次插入时记顺序** ✓。
    fn insert(&mut self, digest: String, principal: Principal) {
        let now = yanshi_core::now_ms();
        self.insert_entry(
            digest,
            TokenEntry {
                principal,
                issued_at: now,
                expires_at: None,
            },
        );
    }

    fn insert_entry(&mut self, digest: String, entry: TokenEntry) {
        if self.tokens.insert(digest.clone(), entry).is_none() {
            self.order.push_back(digest);
        }
    }

    /// 带签发/过期时间恢复一条已持久化的令牌摘要。
    pub fn restore_digest_with_expiry(
        &mut self,
        digest: &str,
        actor: &str,
        role: Role,
        issued_at: Option<i64>,
        expires_at: Option<i64>,
    ) -> Result<()> {
        let digest = CapabilityToken::parse(digest)?.as_str().to_owned();
        let now = yanshi_core::now_ms();
        if expires_at.is_some_and(|exp| now >= exp) {
            return Ok(());
        }
        self.insert_entry(
            digest,
            TokenEntry {
                principal: Principal {
                    actor: actor.to_owned(),
                    role,
                },
                issued_at: issued_at.unwrap_or(now),
                expires_at,
            },
        );
        self.trim_to_cap();
        Ok(())
    }

    /// 超过上限 ⇒ 淘汰最早签发的那枚；返回淘汰数 ✓。
    fn trim_to_cap(&mut self) -> usize {
        let mut evicted = 0;
        while self.tokens.len() > MAX_TOKENS_PER_DOCUMENT {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if self.tokens.remove(&oldest).is_some() {
                evicted += 1;
            }
        }
        evicted
    }

    /// 列出已签发令牌的非敏感摘要（不含明文 secret）。
    pub fn list(&self) -> Vec<TokenSummary> {
        let now = yanshi_core::now_ms();
        self.order
            .iter()
            .filter_map(|digest| {
                let entry = self.tokens.get(digest)?;
                Some(TokenSummary {
                    token_id: digest.clone(),
                    actor: entry.principal.actor.clone(),
                    role: entry.principal.role,
                    issued_at: entry.issued_at,
                    expires_at: entry.expires_at,
                    expired: entry.is_expired_at(now),
                })
            })
            .collect()
    }

    /// 吊销令牌（按明文令牌）。
    pub fn revoke(&mut self, token: &CapabilityToken) -> bool {
        let key = token_digest(token.as_str());
        self.revoke_digest(&key)
    }

    /// 按摘要精确吊销令牌。
    pub fn revoke_digest(&mut self, digest: &str) -> bool {
        self.order.retain(|item| item != digest);
        self.tokens.remove(digest).is_some()
    }

    /// 按 `token_id`（完整 64 位摘要或 ≥8 位唯一前缀）解析出完整摘要并吊销。
    pub fn revoke_by_id(&mut self, token_id: &str) -> Result<Option<String>> {
        let query = token_id.trim().to_ascii_lowercase();
        if query.len() < 8 || !query.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "token_id 至少需要 8 位十六进制摘要前缀（可从 list_tokens 获取）"
            ));
        }
        let matches: Vec<String> = self
            .tokens
            .keys()
            .filter(|digest| digest.starts_with(&query))
            .cloned()
            .collect();
        match matches.len() {
            0 => Ok(None),
            1 => {
                let digest = matches[0].clone();
                self.revoke_digest(&digest);
                Ok(Some(digest))
            }
            n => Err(crate::tools::err_detail!(
                Conflict,
                format!("token_id 前缀 `{query}` 匹配到 {n} 条令牌，请提供更长前缀或完整 64 位 token_id")
            )),
        }
    }

    /// 恢复一个已持久化的令牌（服务端重启，12.7）。
    pub fn restore(&mut self, token: &str, actor: &str, role: Role) -> Result<()> {
        self.restore_with_expiry(token, actor, role, None, None)
    }

    /// 带签发/过期时间恢复一条旧版明文令牌。
    pub fn restore_with_expiry(
        &mut self,
        token: &str,
        actor: &str,
        role: Role,
        issued_at: Option<i64>,
        expires_at: Option<i64>,
    ) -> Result<()> {
        let token = CapabilityToken::parse(token)?;
        let digest = token_digest(token.as_str());
        self.restore_digest_with_expiry(&digest, actor, role, issued_at, expires_at)
    }

    /// 按**已存的摘要**恢复令牌 ✓（审计 H-2③：`meta.json` 里只有摘要 ✓）。
    pub fn restore_digest(&mut self, digest: &str, actor: &str, role: Role) -> Result<()> {
        let digest = CapabilityToken::parse(digest)?.as_str().to_owned();
        self.insert(
            digest,
            Principal {
                actor: actor.to_owned(),
                role,
            },
        );
        self.trim_to_cap();
        Ok(())
    }

    /// 已发放令牌数。
    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    /// 是否没有令牌。
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// 解析令牌对应的主体（不校验传输；已过期返回 None）。
    pub fn principal_of(&self, token: &CapabilityToken) -> Option<&Principal> {
        let now = yanshi_core::now_ms();
        self.tokens
            .get(&token_digest(token.as_str()))
            .filter(|entry| !entry.is_expired_at(now))
            .map(|entry| &entry.principal)
    }

    /// 鉴权：本地传输豁免；其他传输必须提供未过期的有效令牌。
    pub fn authorize(
        &self,
        token: Option<&CapabilityToken>,
        transport: TransportKind,
        fallback_actor: &str,
    ) -> Result<Principal> {
        if transport.is_local() {
            return Ok(Principal {
                actor: fallback_actor.to_owned(),
                role: Role::Owner,
            });
        }
        let Some(token) = token else {
            return Err(crate::tools::err_detail!(
                PermissionDenied,
                "缺少 capability token"
            ));
        };
        let now = yanshi_core::now_ms();
        match self.tokens.get(&token_digest(token.as_str())) {
            Some(entry) if entry.is_expired_at(now) => Err(crate::tools::err_detail!(
                PermissionDenied,
                "capability token 已过期，请重新打开文档签发新令牌"
            )),
            Some(entry) => Ok(entry.principal.clone()),
            None => Err(crate::tools::err_detail!(
                PermissionDenied,
                "capability token 无效或已吊销"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yanshi_core::ErrorCode;

    #[test]
    fn generated_tokens_are_unique_and_well_formed() {
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..64 {
            let token = CapabilityToken::generate();
            assert_eq!(token.as_str().len(), TOKEN_HEX_LEN);
            assert!(token
                .as_str()
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            assert!(seen.insert(token.as_str().to_owned()), "令牌必须唯一");
            assert!(CapabilityToken::parse(token.as_str()).is_ok());
        }
        assert!(CapabilityToken::parse("short").is_err());
        assert!(
            CapabilityToken::parse(&"A".repeat(TOKEN_HEX_LEN)).is_err(),
            "必须小写"
        );
    }

    #[test]
    fn local_transports_are_exempt_and_remote_require_tokens() {
        let mut authority = TokenAuthority::new();
        let (token, evicted) = authority.issue("human:1", Role::Editor);
        assert_eq!(evicted, 0, "空表签发不淘汰任何东西");

        let principal = authority
            .authorize(None, TransportKind::Stdio, "local:stdio")
            .unwrap();
        assert_eq!(principal.actor, "local:stdio");
        assert_eq!(principal.role, Role::Owner);
        assert_eq!(
            authority
                .authorize(None, TransportKind::InProcess, "embedded")
                .unwrap()
                .actor,
            "embedded"
        );

        let error = authority
            .authorize(None, TransportKind::Http, "x")
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        let principal = authority
            .authorize(Some(&token), TransportKind::WebSocket, "x")
            .unwrap();
        assert_eq!(principal.actor, "human:1");
        assert!(principal.role.can_edit());

        let bogus = CapabilityToken::generate();
        assert_eq!(
            authority
                .authorize(Some(&bogus), TransportKind::Http, "x")
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );

        assert!(authority.revoke(&token));
        assert_eq!(authority.len(), 0);
        assert!(authority
            .authorize(Some(&token), TransportKind::Http, "x")
            .is_err());
    }

    #[test]
    fn token_table_is_keyed_by_digest_not_by_plaintext() {
        let mut authority = TokenAuthority::new();
        let (token, _) = authority.issue("human:2", Role::Editor);
        assert_eq!(authority.len(), 1);
        assert!(
            !authority.tokens.contains_key(token.as_str()),
            "表里不许出现令牌原文（泄漏内存即泄漏凭证）"
        );
        let key = authority.tokens.keys().next().unwrap().clone();
        assert_eq!(key.len(), TOKEN_HEX_LEN);
        assert!(key
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_eq!(
            key,
            token_digest(token.as_str()),
            "键必须是 SHA-256 的十六进制"
        );

        assert_eq!(authority.principal_of(&token).unwrap().actor, "human:2");
        assert_eq!(
            authority
                .authorize(Some(&token), TransportKind::Http, "x")
                .unwrap()
                .role,
            Role::Editor
        );
        assert!(authority.revoke(&token));
        assert!(authority.principal_of(&token).is_none());
        assert!(authority
            .authorize(Some(&token), TransportKind::Http, "x")
            .is_err());
        authority
            .restore(token.as_str(), "human:2", Role::Viewer)
            .unwrap();
        assert!(!authority.tokens.contains_key(token.as_str()));
        assert_eq!(authority.principal_of(&token).unwrap().role, Role::Viewer);

        let mut from_disk = TokenAuthority::new();
        let raw = CapabilityToken::generate();
        from_disk
            .restore_digest(&token_digest(raw.as_str()), "human:3", Role::Viewer)
            .unwrap();
        assert_eq!(from_disk.principal_of(&raw).unwrap().actor, "human:3");
    }

    #[test]
    fn roles_shape_permissions() {
        assert!(!Role::Viewer.can_edit());
        assert!(Role::Editor.can_edit());
        assert!(!Role::Editor.can_revert_others());
        assert!(Role::Owner.can_revert_others());
        assert_eq!(Role::Owner.as_str(), "owner");
    }

    #[test]
    fn token_table_evicts_oldest_beyond_cap_and_says_so() {
        let mut authority = TokenAuthority::new();
        let mut issued = Vec::new();
        for _ in 0..MAX_TOKENS_PER_DOCUMENT {
            let (token, evicted) = authority.issue("human:fifo", Role::Editor);
            assert_eq!(evicted, 0, "没到上限不许淘汰任何东西");
            issued.push(token);
        }
        assert_eq!(authority.len(), MAX_TOKENS_PER_DOCUMENT);
        let (extra, evicted) = authority.issue("human:fifo", Role::Editor);
        assert_eq!(
            evicted, 1,
            "超限多签一枚 ⇒ 必须明说淘汰了 1 枚（不许静默降级）"
        );
        assert_eq!(authority.len(), MAX_TOKENS_PER_DOCUMENT, "表不许越过上限");
        assert!(
            authority.principal_of(&issued[0]).is_none(),
            "最早签发的那枚必须是被淘汰的（FIFO）"
        );
        assert!(authority.principal_of(&issued[1]).is_some());
        assert!(
            authority.principal_of(&extra).is_some(),
            "新签的那枚自己当然有效"
        );
        assert!(authority.revoke(&extra), "吊销活的令牌必须返回 true");
        let (again, evicted) = authority.issue("human:fifo", Role::Editor);
        assert_eq!(evicted, 0, "吊销腾出位置后，签发不许淘汰");
        assert!(authority.principal_of(&again).is_some());
    }

    #[test]
    fn restored_table_is_trimmed_to_cap_too() {
        let mut authority = TokenAuthority::new();
        for _ in 0..MAX_TOKENS_PER_DOCUMENT + 8 {
            let token = CapabilityToken::generate();
            authority
                .restore(token.as_str(), "human:restore", Role::Editor)
                .unwrap();
        }
        assert_eq!(
            authority.len(),
            MAX_TOKENS_PER_DOCUMENT,
            "restore 路径也要过同一条上限"
        );
    }

    #[test]
    fn push_is_only_for_websocket() {
        assert!(TransportKind::WebSocket.supports_push());
        assert!(!TransportKind::Stdio.supports_push());
        assert!(!TransportKind::Http.supports_push());
        assert!(TransportKind::Stdio.is_local());
        assert!(!TransportKind::WebSocket.is_local());
    }
}
