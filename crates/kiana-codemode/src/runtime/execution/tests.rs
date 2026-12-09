//! 测试宿主执行内部的调用预算与超时换算。
//! 用例覆盖在途与累计调用上限，以及 Node 定时器的毫秒边界。

use std::time::Duration;

use crate::runtime::protocol::CallTarget;

use super::bridge::HostFailure;
use super::deadline::node_timeout_delay;

#[test]
fn call_budget_detects_duplicate_ids_and_total_exhaustion() {
    let mut shared = super::Shared::default();
    for id in 0..1024 {
        shared.admit_call(id).unwrap();
        shared.track_call(
            id,
            CallTarget::Tool,
            "test",
            None,
            std::time::Instant::now(),
            tokio_util::sync::CancellationToken::new(),
        );
    }
    assert!(matches!(shared.admit_call(0), Err(HostFailure::Bridge(_))));
    assert!(matches!(
        shared.admit_call(1024),
        Err(HostFailure::ToolCallLimitExceeded {
            scope: "total",
            limit: 1024
        })
    ));
}

/// Node 的 `Timeout` 用**未截断**的 `after` 判界：`2147483647.5` 超界 → 1 ms（若先 `trunc`
/// 会误判为合法的 2147483647 ms）；合法的 `2147483647` 原样保留，小数毫秒由
/// `uv_timer_start(uint64_t)` 截断。
#[test]
fn node_timeout_delay_matches_the_timeout_constructor() {
    assert_eq!(
        node_timeout_delay(2_147_483_647.5),
        Duration::from_millis(1)
    );
    assert_eq!(
        node_timeout_delay(2_147_483_647.0),
        Duration::from_millis(2_147_483_647)
    );
    assert_eq!(
        node_timeout_delay(300_000.0),
        Duration::from_millis(300_000)
    );
    assert_eq!(node_timeout_delay(100.5), Duration::from_millis(100));
    assert_eq!(node_timeout_delay(0.5), Duration::from_millis(1));
    assert_eq!(node_timeout_delay(0.0), Duration::from_millis(1));
    assert_eq!(node_timeout_delay(-0.5), Duration::from_millis(1));
    assert_eq!(node_timeout_delay(f64::NAN), Duration::from_millis(1));
    assert_eq!(node_timeout_delay(f64::INFINITY), Duration::from_millis(1));
}
