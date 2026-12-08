#![allow(dead_code)]

use serde_json::Value;
use yanshi_server::{DocumentSettings, Profile, ToolContext, ToolRegistry, Workspace};

/// Full-profile tool registry shared across `yanshi-server` integration tests.
pub fn registry() -> ToolRegistry {
    ToolRegistry::with_profiles(&Profile::ALL)
}

/// Default in-memory workspace shared across `yanshi-server` integration tests.
pub fn workspace() -> Workspace {
    Workspace::in_memory(DocumentSettings::default())
}

/// Call a tool using an existing [`ToolContext`].
pub fn call_ctx(ctx: &mut ToolContext<'_>, name: &str, args: &Value) -> Value {
    registry().call(ctx, name, args)
}

/// Call a tool as document owner (`human:1` / `session:test`).
pub fn call_owner(workspace: &mut Workspace, doc: &str, tool: &str, args: Value) -> Value {
    let mut ctx = ToolContext::new(workspace, doc, "human:1", "session:test").with_owner(true);
    registry().call(&mut ctx, tool, &args)
}

/// RAII guard that removes a temporary directory on drop.
pub struct DirCleanup(pub std::path::PathBuf);
impl Drop for DirCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Unique temporary directory path for integration tests (caller cleans up via [`DirCleanup`]).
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
