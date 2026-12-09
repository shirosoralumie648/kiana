//! 实现确定性运行使用的虚拟时钟和伪随机数生成器。
//! 保留 QuickJS 时钟、种子与调用编号所需的 JavaScript 数值转换。

use std::time::{SystemTime, UNIX_EPOCH};

// ---- 确定性时钟与 PRNG ----

/// 确定性 VM 的时钟：上下文创建期间由种子派生，之后是虚拟时间。
///
/// TS: `VirtualClock`。
#[derive(Debug, Clone, Copy)]
pub(super) struct VirtualClock {
    /// 上下文是否仍在创建（QuickJS 用第一次时钟读播种 `Math.random()`）。
    pub(super) creating: bool,
    /// 起点（ms since epoch）。
    pub(super) started_at: f64,
    /// 当前虚拟时间（ms since epoch），只增不减。
    pub(super) now: f64,
    /// 32 位种子。
    pub(super) seed: u32,
}

/// mulberry32：一个小而快的 PRNG，每次调用一个 32 位输出。
///
/// TS: `prng(seed)`（`Math.imul` 就是 32 位回绕乘法）。
#[derive(Debug, Clone, Copy)]
pub(super) struct Prng {
    state: u32,
}

impl Prng {
    /// `prng(seed)`：`state = seed >>> 0`。
    pub(super) fn new(seed: u32) -> Self {
        Prng { state: seed }
    }

    /// 一次抽取：`state = (state + 0x6d2b79f5) >>> 0`，两次 `Math.imul` 混淆，末了
    /// `(value ^ (value >>> 14)) >>> 0`。
    pub(super) fn next_u32(&mut self) -> u32 {
        self.state = self.state.wrapping_add(0x6d2b_79f5);
        let mut value = (self.state ^ (self.state >> 15)).wrapping_mul(1 | self.state);
        value = value.wrapping_add((value ^ (value >> 7)).wrapping_mul(61 | value)) ^ value;
        value ^ (value >> 14)
    }
}

/// `Math.round`：最近的整数，`.5` 向 +∞（`-0.5` 得 `-0`，`-0.5 < x < 0` 也得 `-0`）。
///
/// 不能写成 `(x + 0.5).floor()`：`0.49999999999999994 + 0.5` 在 f64 里进位成 `1.0`，
/// 而规范（以及 QuickJS 的 `js_round`）取「与 `floor(x)` 的距离是否 ≥ 0.5」，
/// `Math.round(0.49999999999999994)` 因此是 `0` 而不是 `1`。时钟把毫秒喂给
/// `BigInt(Math.round(ms))`，这个差值会直接变成 1 毫秒的偏差。
pub(super) fn js_math_round(x: f64) -> f64 {
    if !x.is_finite() || x == 0.0 || x.fract() == 0.0 {
        return x;
    }
    // 规范：`-0.5 <= x < 0` 的结果是 `-0`（`floor(x) + 1` 会丢掉符号）。
    if x > -0.5 && x < 0.0 {
        return -0.0;
    }
    if x == -0.5 {
        return -0.0;
    }
    let floor = x.floor();
    if x - floor >= 0.5 { floor + 1.0 } else { floor }
}

/// ECMAScript 的 `Math.max(a, b)`（两个参数）。
///
/// 不能直接用 `f64::max`：Rust 的 `f64::max(NaN, x)` 返回 `x`（IEEE 754 的 maxNum），
/// 而 JS 的 `Math.max(NaN, x)` 是 `NaN`。`startedAt` 为 `NaN` 时虚拟时钟必须一直保持
/// `NaN`（下一次时钟读仍抛 `RangeError`），不能因为一条 `now` 有限的投递变回有限值。
/// 两个 `±0` 按规范的 `+0 > -0` 取 `+0`。
///
/// TS: `vm.ts:218` 的 `Math.max(clock.now, next.now)`。
pub(super) fn js_math_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_positive() || b.is_sign_positive() {
            0.0
        } else {
            -0.0
        };
    }
    if a > b { a } else { b }
}

/// ECMAScript 的 `ToInt32`（`wasm` 的 i32 参数就是 `ToInt32`）。
pub(super) fn js_to_int32(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    let modulo = value.trunc().rem_euclid(4_294_967_296.0);
    (modulo as u64 as u32) as i32
}

/// ECMAScript 的 `ToUint32`（`seed >>> 0`）。
pub(super) fn js_to_uint32(value: f64) -> u32 {
    js_to_int32(value) as u32
}

/// ECMAScript 的 `ToUint64`（`a.toNumber()` 进来的调用编号）。
pub(super) fn js_to_uint64(value: f64) -> u64 {
    if !value.is_finite() {
        return 0;
    }
    value.trunc() as i64 as u64
}

/// `BigInt(Math.round(ms)) * 1_000_000n` 交给 `setBigUint64` 的结果（按 2^64 回绕）。
///
/// TS 的表达式 `BigInt(Math.round(clock.now)) * 1_000_000n` 有两个语义：
/// - `BigInt(x)` 要求 `x` 是整数（`Math.round` 的输出总是整数或 `NaN`/`±Infinity`）；
///   `NaN`/`±Infinity` 抛 `RangeError`，`clock_time_get` 于是抛进 VM，最终成为 `crash`。
/// - 乘法**精确**并回绕到 2^64（`DataView.setBigUint64` 截断）。`f64` 只保留 53 位有效位，
///   所以先 `Math.round` 再乘 1e6 与 `(x * 1e6) as u64` 不同：`1e19` 的 `Math.round` 是
///   `1e19`，乘积精确值 `10^25` mod 2^64 = `1590897978359414784`；而直接乘 `1e6` 再转
///   `u64` 会先做浮点乘法（丢低位）再饱和/回绕，结果不同。实现因此走「位移 + 加法」的
///   精确 64×20 位乘法，而不是 `i128` 乘法（后者在 |ms| ≥ 2^103 附近会溢出，debug 构建
///   直接 panic）。
///
/// 返回值：`Err(())` 即 TS 的 `BigInt` 抛 `RangeError`（调用方转成同样的 `crash` 文案）。
pub(super) fn nanos_from_millis(millis: f64) -> Result<u64, ClockError> {
    let rounded = js_math_round(millis);
    // `BigInt(NaN)` / `BigInt(±Infinity)`：`RangeError: The number X cannot be converted to
    // a BigInt because it is not an integer`。
    if !rounded.is_finite() {
        return Err(ClockError { value: rounded });
    }
    // 精确的 `round(ms) * 1_000_000 mod 2^64`。
    //
    // `BigInt(rounded)` 对 `f64` 是精确的（`rounded` 本身是整数），所以第一步先得到一个
    // 64 位补码表示：|rounded| < 2^63 时走 `i64`，更大的值（`f64` 时最大 2^1024）拆成
    // 指数 + 尾数移位。溢出位直接丢弃——这正是 `setBigUint64` 的截断。
    //
    // 拆法：`f64` 整数可以写成 `m * 2^e`（`m` 是 53 位尾数，`e >= 0`）；
    // `x * 10^6 = m * 10^6 << e`，其中 `m * 10^6` 至多 73 位，用 u128 精确算完再左移。
    // 左移 `e` 位后只保留低 64 位；`e >= 64 + 73` 时结果必然是 0。
    let magnitude = rounded.abs();
    if magnitude < 9_007_199_254_740_992.0 {
        // 2^53 以内：直接用 i64 乘法（`1e6 * 2^53` 远小于 2^63）。
        let value = rounded as i64;
        return Ok((value.wrapping_mul(1_000_000)) as u64);
    }
    // 2^53 以上：`rounded` 的尾数是 `mantissa`（53 位），值为 `mantissa * 2^shift`，
    // 其中 `shift = exponent - 1075`（`exponent` 是 f64 的偏置指数，`-1023 - 52` 落在尾数上）。
    let bits = magnitude.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    debug_assert!(exponent > 0 && exponent < 0x7ff, "finite and >= 2^53");
    // 有效位：`1.fraction` 的 53 位整数。
    let mantissa = (bits & 0x000f_ffff_ffff_ffff) | 0x0010_0000_0000_0000;
    let shift = exponent - 1075;
    debug_assert!(shift >= 1, "magnitude >= 2^53");
    // `mantissa * 10^6` 至多 73 位，u128 足够；`10^6 = 2^6 * 5^6`，乘法与左移可交换。
    let scaled = u128::from(mantissa) * 1_000_000u128;
    // 与 `setBigUint64` 一致：只留低 64 位。`scaled << shift` 的低 64 位只取决于
    // `scaled` 的低 `64 - shift` 位（`shift < 64`）；`shift >= 64` 时整个乘积被 2^64 整除。
    let low = scaled as u64;
    let value = if shift >= 64 {
        0
    } else {
        let mask = (1u64 << (64 - shift)) - 1;
        (low & mask) << shift
    };
    // 负数的 `* 1_000_000n` 是负数，`asUintN(64, …)` 按 2^64 取模。
    Ok(if rounded < 0.0 {
        value.wrapping_neg()
    } else {
        value
    })
}

/// `BigInt(Math.round(value))` 拒绝的值（TS 的 `RangeError`）。
pub(super) struct ClockError {
    /// `Math.round` 的结果（`NaN` 或 `±Infinity`）。
    value: f64,
}

impl ClockError {
    /// TS 的 `RangeError` 文案：`The number ${String(value)} cannot be converted to a BigInt
    /// because it is not an integer`。
    pub(super) fn message(&self) -> String {
        format!(
            "The number {} cannot be converted to a BigInt because it is not an integer",
            js_number_to_string(self.value)
        )
    }
}

/// `Date.now()`（ms since epoch）。
///
/// `SystemTime::now()` 早于 UNIX_EPOCH 时 `duration_since` 返回 `Err`，这里取负值——
/// `Date.now()` 对 1970 年之前同样给负数。
pub(super) fn wall_clock_millis() -> f64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as f64,
        Err(error) => -(error.duration().as_millis() as f64),
    }
}

/// `String(number)`（模板字面量里的 `${x}`）：`NaN`/`Infinity` 有各自的文本，
/// 其余与 `JSON.stringify` 的数字格式一致。
pub(super) fn js_number_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    kiana_json::js_num::format_js_number(value)
}
