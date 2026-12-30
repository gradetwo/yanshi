//! # 偃师 Yanshi 核心引擎

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod atom;
pub mod bake;
pub mod blob;
pub mod calibration;
pub mod changeset;
pub mod conflict;
pub mod error;
pub mod fold;
pub mod geometry;
pub mod ids;
pub mod log;
pub mod orientation;
pub mod probe;
pub mod resample;
pub mod rng;
pub mod seq;
pub mod snapshot;
pub mod state;
pub mod stroke_length;
pub mod testkit;
pub mod watch;

pub use atom::{
    payload_bool, payload_f64, payload_str, payload_u64, Atom, AtomId, AtomKind, BlobHash, BlobRef,
    PluginRef, Refs, CAS_THRESHOLD_BYTES, SCHEMA_VERSION, SEQ_UNASSIGNED,
};
pub use bake::{compute_bake_horizon, validate_affine, Affine2D, BakeLayerParams};
pub use blob::{
    plan_gc, run_gc, stage_blob, BlobEntry, BlobLifecycleMetrics, BlobStore, BlobTier, FsBlobStore,
    GcPlan, GcReport, MemoryBlobStore, DEFAULT_ORPHAN_TTL_SECONDS,
};
pub use changeset::{Changeset, ChangesetBuilder};
pub use conflict::{Bbox, ConflictInfo, CONFLICT_ACTOR};
pub use error::{ErrorCode, ErrorContext, Result, YanshiError};
pub use fold::{
    apply, compute_suppressed, fold_atoms, FoldEngine, FoldResult, FoldWarning, WarningKind,
    MAX_FOLD_WARNINGS,
};
pub use ids::{
    now_ms, ActorId, ChangesetId, CheckpointId, DocId, LayerId, MaskId, ObjectId, Seq, SessionId,
    SnapshotId, StyleId, Ulid, UlidGen,
};
pub use log::{AppendOutcome, AtomLog, CommitContext};
pub use seq::{state_at, FoldAppend, IncrementalFolder, StateAt, StateAtCache};
pub use snapshot::{
    crc32, crc32_update, snapshot_decision, Snapshot, SnapshotBase, SnapshotDecision,
    SnapshotStore, SnapshotTrigger,
};
pub use state::{
    Checkpoint, DeclareHead, DocumentState, HeadBase, Layer, LayerType, Mask, MaskPatchMeta,
    MaskPatchOp, Object, ObjectRef, ObjectType, Selection, Style, Transform, Violation,
};
