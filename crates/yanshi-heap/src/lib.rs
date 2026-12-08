//! **把 glibc 堆里已空闲的 arena 归还给 OS（RSS 修复 paint-rss）**。

// 注意：extern 块不生成 rustdoc，所以这里用 // 而不是 ///（否则 clippy 的
#[cfg(target_os = "linux")]
extern "C" {
    fn malloc_trim(pad: usize) -> std::os::raw::c_int;
}

/// **把堆里已空闲的 arena 归还给 OS（Linux：调 `malloc_trim(0)`；别处：空操作）**。
#[cfg(target_os = "linux")]
pub fn release_heap_to_os() -> bool {
    unsafe { malloc_trim(0) == 1 }
}

/// **把堆里已空闲的 arena 归还给 OS（非 Linux：空操作）**。
#[cfg(not(target_os = "linux"))]
pub fn release_heap_to_os() -> bool {
    false
}
