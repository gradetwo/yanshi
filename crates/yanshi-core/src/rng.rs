//! 确定性伪随机数（全仓唯一 xorshift64 实现，禁止各 crate 再复制一份）。

/// 推进 xorshift64 状态并返回新状态（种子为 0 时以黄金常数代替，避免全零不动点）。
#[inline]
pub fn xorshift64_next(state: &mut u64) -> u64 {
    let mut x = if *state == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        *state
    };
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// 下一个 `[0, 1)` 的 `f32`（取高 24 位，与 f32 尾数精度对齐）。
#[inline]
pub fn xorshift64_unit(state: &mut u64) -> f32 {
    ((xorshift64_next(state) >> 40) as f32) * (1.0 / 16_777_216.0)
}

/// 下一个 `[0, 1)` 的 `f64`（取高 53 位，与 f64 尾数精度对齐）。
#[inline]
pub fn xorshift64_unit_f64(state: &mut u64) -> f64 {
    ((xorshift64_next(state) >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
}
