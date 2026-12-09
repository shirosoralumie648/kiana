use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use super::super::clock::{js_math_max, js_math_round, nanos_from_millis};
use super::*;
use crate::runtime::protocol::{VmDeterministic, VmStartData};
use crate::runtime::vm::start_vm;
use crate::wasm::load_quickjs_wasm;

#[tokio::test]
async fn startup_yields_to_host_tasks_and_epoch_does_not_poll_the_step_budget() {
    let wasm = load_quickjs_wasm(None).await.expect("embedded wasm");
    let engine = wasm.engine();
    let mut poll_counts = Vec::new();
    for tick_epoch in [false, true] {
        let started = Arc::new(tokio::sync::Notify::new());
        let notify_host = Arc::clone(&started);
        let (release, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        let polls = Arc::new(AtomicUsize::new(0));
        let count_poll = Arc::clone(&polls);
        let start = start_vm(StartVmOptions {
            data: VmStartData {
                code: "return 1".to_owned(),
                tools: Vec::new(),
                globals: Vec::new(),
                memory_limit_bytes: None,
                store: Default::default(),
                deterministic: Some(VmDeterministic {
                    started_at: 0.0,
                    seed: 1.0,
                }),
            },
            wasm: wasm.clone(),
            max_stack_size: None,
            interrupt_budget: None,
            post: Arc::new(move |message| {
                if matches!(message, WorkerToHostMessage::Started { .. }) {
                    notify_host.notify_one();
                    wait.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                    if tick_epoch {
                        engine.increment_epoch();
                    }
                }
            }),
            should_interrupt: Arc::new(move || {
                count_poll.fetch_add(1, Ordering::Relaxed);
                false
            }),
            force_stop: Arc::new(AtomicBool::new(false)),
        });
        let run_host_task = async {
            tokio::time::timeout(Duration::from_secs(5), started.notified())
                .await
                .unwrap();
            release.send(()).unwrap();
        };
        let (session, ()) = tokio::join!(start, run_host_task);
        session.expect("startup succeeded").dispose_async().await;
        poll_counts.push(polls.load(Ordering::Relaxed));
    }
    assert_eq!(poll_counts[0], poll_counts[1]);
}

/// `BigInt(Math.round(ms)) * 1_000_000n` 交给 `setBigUint64` 的结果（低 64 位）。
///
/// 期望值是**精确**算出来的：把 `Math.round(ms)` 的 f64 值取成整数（`BigInt` 正是
/// 这个语义），乘 `10^6`，再按 2^64 取模。不是 `(ms * 1e6) as u64`（那条路径先做
/// 浮点乘法、再饱和/回绕，`1e19` 就会错）。这些值同时由 TS `startVm` 的
/// `Date.now()` 输出核对过（`tests/vm.rs` 的时钟回归测试）。
#[test]
fn nanos_from_millis_matches_the_bigint_expression() {
    let cases: [(f64, u64); 17] = [
        (0.0, 0),
        (0.5, 1_000_000),
        (1.5, 2_000_000),
        (-1.5, 18_446_744_073_708_551_616), // -1_000_000 mod 2^64
        (-0.5, 0),
        // `Math.round(0.49999999999999994)` 是 0，不是 1（×1e6 会差 1 毫秒）。
        (0.499_999_999_999_999_94, 0),
        (9_007_199_254_740_992.0, 5_188_146_770_730_811_392), // 2^53
        (9_007_199_254_740_994.0, 5_188_146_770_732_811_392), // 2^53 + 2
        (9_223_372_036_854_775_808.0, 0),                     // 2^63
        (1e16, 1_864_712_049_423_024_128),
        (1e18, 2_003_764_205_206_896_640),
        (1e19, 1_590_897_978_359_414_784),
        (-1e19, 16_855_846_095_350_136_832),
        (1e33, 0),
        (1.7e32, 6_917_529_027_641_081_856),
        (1e300, 0),
        (-1e300, 0),
    ];
    for (millis, expected) in cases {
        assert_eq!(
            nanos_from_millis(millis).map_err(|error| error.message()),
            Ok(expected),
            "nanos_from_millis({millis:?})"
        );
    }
}

/// `BigInt` 拒绝 `NaN`/`±Infinity`：TS 的 `RangeError` 文案逐字复刻。
#[test]
fn nanos_from_millis_rejects_non_finite_values() {
    let cases = [
        (f64::NAN, "NaN"),
        (f64::INFINITY, "Infinity"),
        (f64::NEG_INFINITY, "-Infinity"),
    ];
    for (millis, text) in cases {
        let error = nanos_from_millis(millis).expect_err("non-finite must fail");
        assert_eq!(
            error.message(),
            format!(
                "The number {text} cannot be converted to a BigInt because it is not an integer"
            )
        );
    }
}

/// `Math.round` 的边角语义（与 QuickJS 的 `js_round` 实测一致）。
#[test]
fn js_math_round_matches_quickjs() {
    // (输入, 期望值, 期望值是否 -0)
    let cases = [
        (0.499_999_999_999_999_94, 0.0, false),
        (1.499_999_999_999_999_8, 1.0, false),
        (4_503_599_627_370_495.5, 4_503_599_627_370_496.0, false),
        (-4_503_599_627_370_495.5, -4_503_599_627_370_495.0, false),
        (2.500_000_000_000_000_4, 3.0, false),
        (-2.500_000_000_000_000_4, -3.0, false),
        (1_000_000_000_000_000.5, 1_000_000_000_000_001.0, false),
        (2.5, 3.0, false),
        (-2.5, -2.0, false),
        (-1.5, -1.0, false),
        (-0.5, 0.0, true),
        (-0.4, 0.0, true),
        (-0.499_999_999_999_999_94, 0.0, true),
    ];
    for (input, expected, negative_zero) in cases {
        let rounded = js_math_round(input);
        assert_eq!(rounded, expected, "Math.round({input})");
        assert_eq!(
            rounded == 0.0 && rounded.is_sign_negative(),
            negative_zero,
            "Math.round({input}) 的零符号"
        );
    }
}

/// `Math.max` 的 NaN 传染与 `±0`：`f64::max` 这两条都与 JS 不同。
///
/// TS: `vm.ts:218`。`Math.max(NaN, 1)` 是 `NaN`（`f64::max` 会给 `1`），
/// `Math.max(-0, +0)` 是 `+0`（`f64::max` 的零符号未指定）。
#[test]
fn js_math_max_matches_math_max() {
    assert!(js_math_max(f64::NAN, 1.0).is_nan(), "NaN 传染（左）");
    assert!(js_math_max(1.0, f64::NAN).is_nan(), "NaN 传染（右）");
    assert_eq!(js_math_max(1.0, 2.0), 2.0);
    assert_eq!(js_math_max(2.0, 1.0), 2.0);
    assert_eq!(js_math_max(f64::INFINITY, 1.0), f64::INFINITY);
    assert_eq!(js_math_max(f64::NEG_INFINITY, 1.0), 1.0);
    for (a, b, negative_zero) in [(-0.0, 0.0, false), (0.0, -0.0, false), (-0.0, -0.0, true)] {
        let max = js_math_max(a, b);
        assert_eq!(max, 0.0, "Math.max({a:?}, {b:?})");
        assert_eq!(max.is_sign_negative(), negative_zero, "零符号 {a:?} {b:?}");
    }
}
