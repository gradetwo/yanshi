//! yanshi-raw：RAW 解码边界 + 线性展开主链（设计 v3「RAW 导入」）。

pub mod decode;
pub mod develop;
pub mod dng_opcode;
pub mod error;
pub mod frame;
pub mod import;
pub mod lens;
pub mod lens_db;

#[cfg(feature = "test-support")]
pub mod dng_fixture;

pub use decode::{decode_bytes, probe_raw, raw_meta, record_context};
pub use develop::{develop, develop_with_lens, LensExecution};
pub use error::{RawError, Result};
pub use frame::{
    AppliedLensProfile, CalibrationMatrix, CfaGrid, CfaPattern, Channel, DecodedRaw, Demosaic,
    DevelopOptions, DevelopedImage, FileLensCorrection, HighlightMode, LensCorrectionPlan,
    LensExif, RawDevelopRecord, RawFileMeta, RawFrame, RawMeta, RawProbe, RecordContext, TcaParams,
    ToneMode, VignetteModel, WarpModel, WarpRectilinearSet, WbMode,
};
pub use import::{plan_import, plan_import_with_db, ImportPlan, LensCorrection, ParsedRawOptions};
