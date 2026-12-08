//! # 偃师 Yanshi 零依赖 HTTP/1.1 与 WebSocket 传输层

#![forbid(unsafe_code)]
#![warn(missing_docs)]

/// **★ GPU 分流策略（**第 281 轮 ✓）★**
pub mod gpu_policy;
pub mod http;
pub mod server;
pub mod sha1;
pub mod viewer;
pub mod ws;

pub use http::{Method, Request, Response, MAX_BODY_BYTES};
pub use server::{serve, HttpOptions, ServerHandle, ServerState};
pub use sha1::{sha1, Sha1};
pub use ws::{
    accept_key, is_valid_client_key, read_frame, read_message, write_frame, Frame, OpCode,
};
