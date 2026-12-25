//! `/health` 与 GPU / 缓存 / 内存遥测端点（由 `server.rs` 拆分）。

use super::*;

pub(super) fn health(state: &ServerState, request: &Request) -> Response {
    if !health_detail_allowed(
        &state.options.bind,
        expected_api_key().as_deref(),
        provided_api_key(request).as_deref(),
    ) {
        return Response::json(
            200,
            &json!({
                "ok": true,
                "detail": "withheld",
                "note": "服务绑在对外地址上，且请求没带有效的 YANSHI_API_KEY ⇒ 只报存活状态与 wasm；用 X-Yanshi-Key 头带密钥可取完整信息（别放 URL ⇒ 会进访问日志）",
                "wasm": wasm_available(state),
            }),
        );
    }
    let documents = state
        .workspace
        .read()
        .map(|workspace| workspace.len())
        .unwrap_or(0);
    let (gpu_available, gpu_reason) = gpu_probe();
    let mut body = json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "commit": option_env!("YANSHI_COMMIT").unwrap_or("unknown"),
        "built": option_env!("YANSHI_BUILD_TIME").unwrap_or("unknown"),
        "build": build_identity(),
        "documents": documents,
        "requests": state.requests.load(Ordering::Relaxed),
        "connections": state.connections.load(Ordering::Relaxed),
        "uptime_ms": yanshi_core::now_ms() - state.started_at,
        "profiles": state.registry.profiles().iter().map(|p| p.as_str()).collect::<Vec<_>>(),
        "tools": state.registry.len(),
        "wasm": wasm_available(state),
        "cache": cache_stats(state),
        "alloc_probe_sites": yanshi_render::alloc_probe::sites_snapshot()
            .iter()
            .map(|(file, bytes, count)| {
                (
                    String::from(*file),
                    serde_json::json!({"bytes": bytes, "count": count}),
                )
            })
            .collect::<serde_json::Map<_, _>>(),
        "alloc_probe": yanshi_render::alloc_probe::snapshot()
            .iter()
            .map(|(name, bytes, count)| {
                (
                    String::from(*name),
                    serde_json::json!({"bytes": bytes, "count": count}),
                )
            })
            .collect::<serde_json::Map<_, _>>(),
        "bitmap_cache": bitmap_cache_stats(state),
        "region_cache": region_cache_stats(state),
        "below_reuse": below_reuse_count(state),
        "below_missing": below_missing_count(state),
        "below_wanted": below_wanted_count(state),
        "below_groups": below_groups_count(state),
        "below_groups_peak": below_groups_peak_count(state),
        "render_backend": yanshi_render::last_backend().as_str(),
        "gpu_probe": {
            "available": gpu_available,
            "reason": gpu_reason,
        },
        "gpu_adapter_note": gpu_reason,
        "max_channel_delta": render_delta_json(),
        "gpu_stage_upload_us": stage_timing_json()["upload_us"].clone(),
        "gpu_stage_submit_us": stage_timing_json()["submit_us"].clone(),
        "gpu_stage_readback_us": stage_timing_json()["readback_us"].clone(),
        "gpu_stage_verify_us": stage_timing_json()["verify_us"].clone(),
        "gpu_stage_gpu_us": stage_timing_json()["gpu_us"].clone(),
        "gpu_stage_copy_us": stage_timing_json()["copy_us"].clone(),
        "gpu_stage_calls": stage_timing_json()["calls"].clone(),
        "spectral_gpu": spectral_gpu_timing_json(),
        "filter_gpu": filter_gpu_timing_json(),
    "verified_blobs": stage_timing_len(),
        "selfcheck_max_channel_delta": gpu_selfcheck_delta(),
        "max_channel_delta_note": gpu_selfcheck_note(),
        "gpu_mode": GPU_MODE.get().cloned().unwrap_or_else(|| "auto".to_owned()),
        "blob_fsync": if state
            .workspace
            .read()
            .map(|workspace| workspace.store().unsupported_sync())
            .unwrap_or(false)
        {
            "unsupported"
        } else {
            "ok"
        },
        "rss_bytes": rss_bytes(),
    });
    if let Some(map) = body.as_object_mut() {
        map.insert(
            "max_body_bytes".to_owned(),
            json!(crate::http::MAX_BODY_BYTES),
        );
        map.insert(
            "max_upload_bytes".to_owned(),
            json!(yanshi_server::file_source::max_upload_bytes()),
        );
        map.insert(
            "journal_fsync".to_owned(),
            json!(yanshi_server::persist::fsync_enabled()),
        );
    }
    Response::json(200, &body)
}

pub(super) fn below_groups_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!(0);
    };
    json!(workspace.below_groups_count())
}

pub(super) fn below_groups_peak_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!(0);
    };
    json!(workspace.below_groups_peak())
}

pub(super) fn below_reuse_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    json!(workspace.below_reuse_count())
}

pub(super) fn region_cache_stats(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    let (hits, misses, stale, evicted) = workspace.region_cache_hits_misses();
    json!({"hits": hits, "misses": misses, "stale": stale, "evicted": evicted})
}

pub(super) fn below_missing_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    json!(workspace.below_missing_count())
}

pub(super) fn below_wanted_count(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    json!(workspace.below_wanted_count())
}

#[cfg(feature = "gpu")]
pub(super) fn gpu_adapter_probe() -> (bool, String) {
    fn block_on<F: std::future::Future>(fut: F) -> F::Output {
        use std::task::{Context, Poll};
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        let mut fut = Box::pin(fut);
        loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) {
        Ok(a) => {
            let info = a.get_info();
            let device_ok = block_on(a.request_device(&wgpu::DeviceDescriptor::default()))
                .map(|(_, _)| true)
                .unwrap_or(false);
            let detail = format!(
                "adapter:{:?}:{:?}:{}:device={}",
                info.backend, info.device_type, info.name, device_ok
            );
            (true, detail)
        }
        Err(e) => (false, format!("no_adapter:{e:?}")),
    }
}

#[cfg(not(feature = "gpu"))]
pub(super) fn gpu_adapter_probe() -> (bool, String) {
    (false, "feature_gpu_not_enabled".to_owned())
}

pub(super) fn stage_timing_len() -> usize {
    yanshi_render::verified_blobs_len()
}

pub(super) fn render_delta_json() -> serde_json::Value {
    match yanshi_render::render_delta() {
        Some(v) => serde_json::json!(v),
        None => serde_json::Value::Null,
    }
}

#[cfg(feature = "gpu")]
pub(super) fn spectral_gpu_timing_json() -> serde_json::Value {
    let (upload_us, submit_us, readback_us, calls) =
        yanshi_gpu::spectral::last_spectral_stage_timing_us();
    serde_json::json!({
        "compiled_with_gpu": true,
        "upload_us": upload_us,
        "submit_us": submit_us,
        "readback_us": readback_us,
        "calls": calls,
    })
}

#[cfg(not(feature = "gpu"))]
pub(super) fn spectral_gpu_timing_json() -> serde_json::Value {
    serde_json::json!({
        "compiled_with_gpu": false,
        "upload_us": 0,
        "submit_us": 0,
        "readback_us": 0,
        "calls": 0,
    })
}

pub(super) fn stage_timing_json() -> serde_json::Value {
    let (upload, submit, readback, verify, gpu, calls) = yanshi_render::gpu_stage_timing();
    serde_json::json!({
        "upload_us": upload,
        "submit_us": submit,
        "readback_us": readback,
        "verify_us": verify,
        "gpu_us": gpu,
        "copy_us": yanshi_render::gpu_copy_timing(),
        "calls": calls,
    })
}

#[cfg(feature = "gpu")]
pub(super) fn gpu_selfcheck_delta() -> serde_json::Value {
    match crate::gpu_policy::selfcheck::run() {
        Some(r) => serde_json::json!(r.max_channel_delta),
        None => serde_json::Value::Null,
    }
}

#[cfg(not(feature = "gpu"))]
pub(super) fn gpu_selfcheck_delta() -> serde_json::Value {
    serde_json::Value::Null
}

#[cfg(feature = "gpu")]
pub(super) fn gpu_selfcheck_note() -> String {
    match crate::gpu_policy::selfcheck::run() {
        Some(r) => format!(
            "本条是**自检**的差值（{} 像素与 CPU 真值逐位对比）；\
             **渲染路**的差值在 `max_channel_delta`；**渲染路未做比对时为 null**（§6.3）",
            r.pixels
        ),
        None => "本机没有可用 GPU 适配器 ⇒ 未做 GPU／CPU 比对（§6.3）".to_owned(),
    }
}

#[cfg(not(feature = "gpu"))]
pub(super) fn gpu_selfcheck_note() -> String {
    "构建未开启 gpu feature ⇒ 未做 GPU／CPU 比对（§6.3）".to_owned()
}

pub(super) fn gpu_probe() -> (bool, String) {
    let mode = GPU_MODE.get().map(String::as_str).unwrap_or("auto");
    if mode == "off" {
        return (false, "disabled_by_flag".to_owned());
    }
    static CACHED_GPU_PROBE: std::sync::OnceLock<(bool, String)> = std::sync::OnceLock::new();
    CACHED_GPU_PROBE.get_or_init(gpu_probe_uncached).clone()
}

pub(super) fn gpu_probe_uncached() -> (bool, String) {
    let mut has_render_node = false;
    if let Ok(entries) = std::fs::read_dir("/dev/dri") {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("renderD") {
                has_render_node = true;
                break;
            }
        }
    }
    let mut has_bound_driver = false;
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("card")
                && !name.contains('-')
                && std::fs::metadata(entry.path().join("device/driver")).is_ok()
            {
                has_bound_driver = true;
                break;
            }
        }
    }
    let (adapter_ok, adapter_reason) = gpu_adapter_probe();
    if adapter_reason != "feature_gpu_not_enabled" {
        return (adapter_ok, adapter_reason);
    }
    if has_render_node {
        let reason = if has_bound_driver {
            "render_node_present".to_owned()
        } else {
            "render_node_without_bound_driver".to_owned()
        };
        (true, reason)
    } else {
        (false, "host_has_no_render_node".to_owned())
    }
}

pub(super) fn bitmap_cache_stats(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    let (hits, misses) = workspace.bitmap_cache_hits_misses();
    let missed_bytes = workspace.bitmap_cache_missed_bytes();
    json!({"hits": hits, "misses": misses, "missed_bytes": missed_bytes})
}

pub(super) fn cache_stats(state: &ServerState) -> serde_json::Value {
    let Ok(workspace) = state.workspace.read() else {
        return json!({"error": "工作区锁中毒"});
    };
    let (tiles, used_bytes, evictions, misses, hits) = workspace.cache_stats();
    json!({
        "tiles": tiles,
        "used_bytes": used_bytes,
        "evictions": evictions,
        "misses": misses,
        "hits": hits,
        "pixel_bytes_estimate": workspace.pixel_bytes_estimate(),
    })
}

pub(super) fn rss_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages.saturating_mul(4096))
}

#[cfg(feature = "gpu")]
pub(super) fn filter_gpu_timing_json() -> serde_json::Value {
    let (lut_calls, lut_last_us) = yanshi_gpu::color_lut::color_lut_gpu_stats();
    let (
        motion_calls,
        radial_calls,
        edge_calls,
        geo_warp_calls,
        relief_calls,
        vignette_calls,
        spatial_last_us,
    ) = yanshi_gpu::spatial_blur::spatial_blur_gpu_stats();
    let (chain_calls, chain_ops_fused) = yanshi_gpu::spatial_blur::spatial_blur_chain_stats();
    serde_json::json!({
        "compiled_with_gpu": true,
        "color_lut_calls": lut_calls,
        "color_lut_last_us": lut_last_us,
        "motion_blur_calls": motion_calls,
        "radial_blur_calls": radial_calls,
        "edge_detect_calls": edge_calls,
        "geo_warp_calls": geo_warp_calls,
        "relief_calls": relief_calls,
        "vignette_calls": vignette_calls,
        "chain_calls": chain_calls,
        "chain_ops_fused": chain_ops_fused,
        "spatial_last_us": spatial_last_us,
    })
}

#[cfg(not(feature = "gpu"))]
pub(super) fn filter_gpu_timing_json() -> serde_json::Value {
    serde_json::json!({
        "compiled_with_gpu": false,
        "color_lut_calls": 0,
        "color_lut_last_us": 0,
        "motion_blur_calls": 0,
        "radial_blur_calls": 0,
        "edge_detect_calls": 0,
        "geo_warp_calls": 0,
        "relief_calls": 0,
        "vignette_calls": 0,
        "chain_calls": 0,
        "chain_ops_fused": 0,
        "spatial_last_us": 0,
    })
}
