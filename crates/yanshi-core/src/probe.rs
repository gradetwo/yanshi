//! 探针计时器：wasm32 上绝不触碰 `Instant`（第 592 轮；目标第 13 条）。
/// **∴ 非 wasm：真计时 ✗**（**与 `Instant` 语义相同 ✓）
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
pub struct ProbeClock(std::time::Instant);

#[cfg(not(target_arch = "wasm32"))]
impl ProbeClock {
    /// **∴ 取当前时刻 ✗**（**只有非 wasm 才真的调用 `Instant::now()` ✓）
    #[inline]
    pub fn now() -> Self {
        Self(std::time::Instant::now())
    }

    /// **∴ 已过去的时长 ✗**（**与 `Instant::elapsed` 同义 ✓）
    #[inline]
    pub fn elapsed(&self) -> std::time::Duration {
        self.0.elapsed()
    }

    /// **∴ 与另一个时刻的差 ✗**（**与 `Instant::duration_since` 同义 ✓）
    #[inline]
    pub fn duration_since(&self, earlier: ProbeClock) -> std::time::Duration {
        self.0.duration_since(earlier.0)
    }
}

/// **∴ wasm32：哑计时器 ✗**（**∵ 这个目标不支持 `Instant` ✓）
#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy)]
pub struct ProbeClock;

#[cfg(target_arch = "wasm32")]
impl ProbeClock {
    /// **∴ 不触碰 `Instant` ✗**（**∴ 于是**永不 panic ✓）
    #[inline]
    pub fn now() -> Self {
        Self
    }

    /// **∴ 恒为零 ✗**（**与既有注释「wasm32 上恒为零」一致 ✓）
    #[inline]
    pub fn elapsed(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }

    /// **∴ 恒为零 ✗**（**wasm 上没有真实时刻 ⇒ 差也是零 ✓）
    #[inline]
    pub fn duration_since(&self, _earlier: ProbeClock) -> std::time::Duration {
        std::time::Duration::ZERO
    }
}
