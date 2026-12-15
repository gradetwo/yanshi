//! 令牌管理工具（`list_tokens` / `issue_token` / `revoke_token`），全部受 owner 权限守卫。

use serde_json::{json, Value};
use yanshi_core::Result;

use super::{ok_response, optional_str, require_str, ToolContext};

fn require_owner_for_tokens(ctx: &ToolContext<'_>, action: &str) -> Result<()> {
    if ctx.role != crate::token::Role::Owner {
        return Err(err_detail!(
            PermissionDenied,
            format!(
                "{action}只允许 owner；当前角色是 {}（editor/viewer 请让 owner 来操作）",
                ctx.role.as_str()
            )
        ));
    }
    Ok(())
}

pub(super) fn read_list_tokens(ctx: &ToolContext<'_>) -> Result<Value> {
    require_owner_for_tokens(ctx, "查看令牌列表")?;
    let tokens = ctx.workspace.list_tokens(&ctx.doc_id)?;
    Ok(ok_response(json!({
        "doc_id": ctx.doc_id,
        "count": tokens.len(),
        "tokens": tokens,
    })))
}

pub(super) fn write_issue_token(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    require_owner_for_tokens(ctx, "签发令牌")?;
    let actor = require_str(args, "actor")?;
    let role_str = optional_str(args, "role").unwrap_or_else(|| "editor".to_owned());
    let role = match role_str.as_str() {
        "owner" => crate::token::Role::Owner,
        "editor" => crate::token::Role::Editor,
        "viewer" => crate::token::Role::Viewer,
        other => {
            bail_invalid!("未知角色 `{other}` ⇒ 支持 owner / editor / viewer");
        }
    };
    let (token, evicted) = ctx.workspace.issue_token(&ctx.doc_id, &actor, role)?;
    Ok(ok_response(json!({
        "doc_id": ctx.doc_id,
        "actor": actor,
        "role": role.as_str(),
        "token": token.as_str(),
        "evicted_old_tokens": evicted,
    })))
}

pub(super) fn write_revoke_token(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    require_owner_for_tokens(ctx, "吊销令牌")?;
    let raw_token = optional_str(args, "token");
    let token_id = optional_str(args, "token_id");
    let (removed, remaining) = match (raw_token, token_id) {
        (Some(_), Some(_)) => {
            bail_invalid!("token 与 token_id 只需提供其中一个");
        }
        (Some(raw), None) => {
            let token = crate::token::CapabilityToken::parse(&raw).map_err(|_| {
                err_detail!(InvalidArgument, "token 形态不对（应为 64 位小写十六进制）")
            })?;
            ctx.workspace.revoke_token(&ctx.doc_id, &token)?
        }
        (None, Some(id)) => {
            let (digest, remaining) = ctx.workspace.revoke_token_by_id(&ctx.doc_id, &id)?;
            (digest.is_some(), remaining)
        }
        (None, None) => {
            bail_invalid!("缺少参数：请提供 token（明文）或 token_id（可从 list_tokens 获取）");
        }
    };
    if !removed {
        return Err(err_detail!(
            ReferenceNotFound,
            format!(
                "文档 {} 下没有这个令牌（可能已吊销，或它属于别的文档）",
                ctx.doc_id
            )
        ));
    }
    Ok(ok_response(json!({
        "revoked": true,
        "doc_id": ctx.doc_id,
        "remaining_tokens": remaining,
    })))
}
