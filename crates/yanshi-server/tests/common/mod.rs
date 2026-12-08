#![allow(dead_code)]

use serde_json::Value;
use yanshi_server::{DocumentSettings, Profile, ToolContext, ToolRegistry, Workspace};

pub fn registry() -> ToolRegistry {
    ToolRegistry::with_profiles(&Profile::ALL)
}

pub fn workspace() -> Workspace {
    Workspace::in_memory(DocumentSettings::default())
}

pub fn call_ctx(ctx: &mut ToolContext<'_>, name: &str, args: &Value) -> Value {
    registry().call(ctx, name, args)
}

pub fn call_owner(workspace: &mut Workspace, doc: &str, tool: &str, args: Value) -> Value {
    let mut ctx = ToolContext::new(workspace, doc, "human:1", "session:test").with_owner(true);
    registry().call(&mut ctx, tool, &args)
}

pub struct DirCleanup(pub std::path::PathBuf);
impl Drop for DirCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn temp_dir(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "yanshi_test_{}_{}_{}_{}",
        tag,
        std::process::id(),
        nanos,
        seq
    ));
    let _ = std::fs::remove_dir_all(&path);
    path
}

/// Call a tool on `doc` as default test actor (`human:1` / `session:test`).
pub fn call_doc(workspace: &mut Workspace, doc: &str, tool: &str, args: &Value) -> Value {
    let mut ctx = ToolContext::new(workspace, doc, "human:1", "session:test");
    registry().call(&mut ctx, tool, args)
}

/// Call a tool on `doc` as document owner waiting up to 4s for render.
pub fn call_owner_wait(workspace: &mut Workspace, doc: &str, tool: &str, args: &Value) -> Value {
    let mut ctx = ToolContext::new(workspace, doc, "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    registry().call(&mut ctx, tool, args)
}
