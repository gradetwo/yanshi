//! # 偃师 Yanshi 无头服务端

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod blob_codec;

pub mod annotations;
pub mod archive;
pub mod base64;
pub mod broadcast;
pub mod diagnostics;
pub mod document;
pub mod file_source;
pub mod fonts;
pub mod inflight;
pub mod job;
pub mod persist;
pub mod planner_cell_score;
pub mod service;
pub mod timings;
pub mod token;
pub mod tools;
pub mod verify;

pub use annotations::{
    Annotation, AnnotationFilter, AnnotationId, AnnotationIntent, AnnotationStatus,
    AnnotationStore, AnnotationTarget, AnnotationType, NewAnnotation,
};
pub use broadcast::{
    tile_bounds, BroadcastEvent, BroadcastStats, Broadcaster, Delivery, PushChannel, Subscriber,
    SubscriberId,
};
pub use diagnostics::{
    collect, DiagnosticsBundle, DiagnosticsRequest, Limits, LogStats, SurfaceFacts,
};
pub use document::{
    CommitResult, Document, DocumentSettings, NewDocument, RenderStatus, RenderedPreview,
};
pub use inflight::{InflightGuard, InflightInfo, InflightOp, InflightRegistry};
pub use job::{Job, JobId, JobManager, JobStatus, DEFAULT_JOB_TTL_SECONDS};
pub use persist::{DocumentMeta, FileStore, TokenRecord};
pub use service::{DocEvictionStats, DocThumbSize, DocumentSummary, LoadedDocumentInfo, Workspace};
pub use timings::{CommitPhases, Phase, ToolTimings};
pub use token::{
    ensure_doc_scope, CapabilityToken, Principal, Role, Session, TokenAuthority, TransportKind,
    TOKEN_HEX_LEN,
};
pub use tools::{
    commit_response, error_response, ok_response, profile_summary, validate_args, ParamKind,
    ParamSpec, PreviewInfo, Profile, ToolContext, ToolRegistry, ToolSpec, ToolsListQuery,
    PHOTO_TOOLS, SVG_TOOLS,
};
