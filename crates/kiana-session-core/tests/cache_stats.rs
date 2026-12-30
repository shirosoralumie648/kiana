//! TS: `test/cache-stats.test.ts`（11 例）。

use crate::common;

use common::*;
use kiana_agent_core::AgentMessage;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantRole, ModelCostRates, StopReason, Usage,
    UsageCost,
};
use kiana_session_core::cache_stats::{
    CACHE_TTL_MS, CacheMiss, CacheMissReason, LONG_CACHE_TTL_MS, ModelPriceInfo, ModelPriceSource,
    STALE_CACHE_MIN_CONTEXT_TOKENS, collect_cache_misses, compute_cache_waste,
    compute_perfect_cache_attribution, detect_cache_miss, recent_cache_miss, stale_cache_estimate,
};
use kiana_session_core::session_manager::{
    FileEntry, SessionEntry, SessionMessageEntry, SessionMessageType, UsageEntry, UsageEntryType,
    parse_session_entries,
};

const ZERO_COST: UsageCost = UsageCost {
    input: 0.0,
    output: 0.0,
    cache_read: 0.0,
    cache_write: 0.0,
    total: 0.0,
    total_from_provider: None,
};

/// `getModel: () => ({ cost: { cacheRead: 0.3 } })`。
struct Models;

impl ModelPriceSource for Models {
    fn get_model(&self, _provider: &str, _model_id: &str) -> Option<ModelPriceInfo> {
        Some(ModelPriceInfo { cache_read: 0.3 })
    }
}

struct Options {
    input: u64,
    cache_read: u64,
    cache_write: u64,
    cache_write1h: Option<u64>,
    cost: UsageCost,
    model: &'static str,
    timestamp: i64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            input: 0,
            cache_read: 0,
            cache_write: 0,
            cache_write1h: None,
            cost: ZERO_COST,
            model: "test-model",
            timestamp: 0,
        }
    }
}

fn assistant(options: Options) -> AssistantMessage {
    AssistantMessage {
        role: AssistantRole::Assistant,
        content: Vec::<AssistantContentBlock>::new(),
        api: "anthropic-messages".to_string(),
        provider: "test".to_string(),
        model: options.model.to_string(),
        usage: Usage {
            input: options.input,
            output: 10,
            cache_read: options.cache_read,
            cache_write: options.cache_write,
            cache_write1h: options.cache_write1h,
            reasoning: None,
            total_tokens: 0,
            cost: options.cost,
            cache_read_evidence: None,
            web_search_requests: 0,
        },
        stop_reason: StopReason::Stop,
        timestamp: options.timestamp,
        ..Default::default()
    }
}

fn assistant_entry(message: &AssistantMessage) -> SessionEntry {
    SessionEntry::Message(SessionMessageEntry {
        kind: SessionMessageType::Marker,
        id: "x".to_string(),
        parent_id: None,
        timestamp: String::new(),
        message: AgentMessage::Standard(kiana_ai::types::Message::Assistant(message.clone())),
        raw_message: None,
    })
}

fn usage_entry(kind: &str, timestamp: i64) -> SessionEntry {
    SessionEntry::Usage(UsageEntry {
        kind: UsageEntryType::Marker,
        id: format!("usage-{kind}"),
        parent_id: None,
        timestamp: kiana_ai::model_catalog::js_date_to_iso_string(timestamp),
        kind_name: kind.to_string(),
        provider: "test".to_string(),
        model: "test-model".to_string(),
        usage: Usage {
            input: 0,
            output: 0,
            cache_read: 100_000,
            cache_write: 0,
            cache_write1h: None,
            reasoning: None,
            total_tokens: 100_000,
            cost: ZERO_COST,
            cache_read_evidence: None,
            web_search_requests: 0,
        },
        note: None,
        raw_entry: None,
    })
}

fn cost_with(cache_read: f64, cache_write: f64) -> UsageCost {
    UsageCost {
        cache_read,
        cache_write,
        ..ZERO_COST
    }
}

/// 第一轮：全新写入 100k 缓存，$3.75/M。
fn turn1() -> AssistantMessage {
    assistant(Options {
        cache_write: 100_000,
        cost: cost_with(0.0, 0.375),
        timestamp: 0,
        ..Default::default()
    })
}

/// 第二轮：健康，全部按 $0.30/M 读回。
fn turn2() -> AssistantMessage {
    assistant(Options {
        cache_read: 100_000,
        cache_write: 5_000,
        cost: cost_with(0.03, 0.019),
        timestamp: 60_000,
        ..Default::default()
    })
}

fn close_to(actual: f64, expected: f64, digits: i32) {
    let tolerance = 0.5 * 10f64.powi(-digits);
    assert!(
        (actual - expected).abs() < tolerance,
        "expected {actual} to be close to {expected} (tolerance {tolerance})"
    );
}

#[test]
fn perfect_cache_attribution_prices_cold_growth_equal_and_shrinking_prompts() {
    let request = |input, cache_read, cache_write| {
        assistant_entry(&assistant(Options {
            input,
            cache_read,
            cache_write,
            ..Default::default()
        }))
    };
    let mut failed = assistant(Options::default());
    failed.stop_reason = StopReason::Error;
    failed.usage.output = 0;
    let entries = [
        request(80, 0, 20),
        assistant_entry(&failed),
        usage_entry("cache_warm", 1),
        request(20, 100, 40),
        request(160, 0, 0),
        request(60, 30, 0),
    ];
    let mut priced_prompts = Vec::new();
    let totals = compute_perfect_cache_attribution(&entries, |provider, model, prompt| {
        assert_eq!((provider, model), ("test", "test-model"));
        priced_prompts.push(prompt);
        Some(ModelCostRates {
            input: if prompt >= 150 { 3.0 } else { 2.0 },
            cache_read: 0.5,
            output: 4.0,
            cache_write: 100.0,
        })
    });
    assert_eq!(priced_prompts, [100, 160, 160, 90]);
    assert_eq!(totals.cache_read_tokens, 260);
    assert_eq!(totals.re_prefill_tokens, 250);
    assert_eq!(totals.output_tokens, 40);
    close_to(totals.cache_read_cost_usd.unwrap(), 0.00013, 12);
    close_to(totals.re_prefill_cost_usd.unwrap(), 0.00056, 12);
    close_to(totals.output_cost_usd.unwrap(), 0.00016, 12);
    close_to(totals.cache_hit_rate.unwrap(), 260.0 / 510.0, 12);
}

#[test]
fn perfect_cache_attribution_retains_tokens_when_pricing_is_unavailable() {
    let entries = [assistant_entry(&turn1()), assistant_entry(&turn2())];
    let totals = compute_perfect_cache_attribution(&entries, |_, _, _| None);
    assert_eq!(totals.cache_read_tokens, 100_000);
    assert_eq!(totals.re_prefill_tokens, 105_000);
    assert_eq!(totals.output_tokens, 20);
    assert_eq!(totals.cache_read_cost_usd, None);
    assert_eq!(totals.re_prefill_cost_usd, None);
    assert_eq!(totals.output_cost_usd, None);
    let empty = compute_perfect_cache_attribution(&[], |_, _, _| None);
    assert_eq!(empty.cache_hit_rate, None);
    assert_eq!(empty.cache_read_cost_usd, Some(0.0));
}

#[test]
fn perfect_cache_attribution_reads_legacy_usage_and_breaks_on_missing_counts() {
    let mut legacy = assistant_entry(&turn1());
    let SessionEntry::Message(entry) = &mut legacy else {
        unreachable!();
    };
    let raw = serde_json::json!({
        "role": "assistant",
        "provider": "legacy",
        "model": "test-model",
        "content": null,
        "usage": {"input": 5, "cacheRead": 15, "cacheWrite": 10, "output": 4}
    });
    entry.message = AgentMessage::Custom(Box::new(
        raw.as_object().unwrap().clone().into_iter().collect(),
    ));
    let mut incomplete = legacy.clone();
    let SessionEntry::Message(entry) = &mut incomplete else {
        unreachable!();
    };
    let AgentMessage::Custom(object) = &mut entry.message else {
        unreachable!();
    };
    object.shift_remove("usage");

    let entries = [legacy.clone(), legacy.clone(), incomplete, legacy];
    let totals = compute_perfect_cache_attribution(&entries, |provider, model, prompt| {
        assert_eq!((provider, model, prompt), ("legacy", "test-model", 30));
        Some(ModelCostRates::default())
    });
    assert_eq!(totals.cache_read_tokens, 30);
    assert_eq!(totals.re_prefill_tokens, 60);
    assert_eq!(totals.output_tokens, 12);
    assert_eq!(totals.re_prefill_cost_usd, Some(0.0));
}

mod compute_cache_waste {
    use super::*;

    /// TS: "accumulates missed tokens and cost across turns"
    #[test]
    fn accumulates_missed_tokens_and_cost_across_turns() {
        // 第三轮：全 miss，上一轮 105k prompt 按 $3.75/M 重新计费。
        let turn3 = assistant(Options {
            cache_write: 110_000,
            cost: cost_with(0.0, 0.4125),
            timestamp: 120_000,
            ..Default::default()
        });
        let totals = compute_cache_waste(
            &[
                assistant_entry(&turn1()),
                assistant_entry(&turn2()),
                assistant_entry(&turn3),
            ],
            &Models,
        );
        assert_eq!(totals.missed_tokens, 105_000.0);
        // 105k 按 ($3.75 - $0.30)/M。
        close_to(totals.missed_cost, 0.36225, 5);
    }

    /// TS: "counts nothing for healthy sessions"
    #[test]
    fn counts_nothing_for_healthy_sessions() {
        let totals = compute_cache_waste(
            &[assistant_entry(&turn1()), assistant_entry(&turn2())],
            &Models,
        );
        assert_eq!(totals.missed_tokens, 0.0);
        assert_eq!(totals.missed_cost, 0.0);
    }

    /// TS: "skips the turn after a compaction reset"
    #[test]
    fn skips_the_turn_after_a_compaction_reset() {
        let reset = compaction_entry("c", None, "summary", "x");
        let after_reset = assistant(Options {
            cache_write: 20_000,
            cost: cost_with(0.0, 0.075),
            ..Default::default()
        });
        let totals = compute_cache_waste(
            &[
                assistant_entry(&turn1()),
                reset,
                assistant_entry(&after_reset),
            ],
            &Models,
        );
        assert_eq!(totals.missed_tokens, 0.0);
    }

    /// TS: "counts misses caused by model switches"
    #[test]
    fn counts_misses_caused_by_model_switches() {
        let other_model = assistant(Options {
            cache_write: 100_000,
            cost: cost_with(0.0, 0.375),
            model: "other-model",
            ..Default::default()
        });
        let totals = compute_cache_waste(
            &[assistant_entry(&turn1()), assistant_entry(&other_model)],
            &Models,
        );
        assert_eq!(totals.missed_tokens, 100_000.0);
        assert_eq!(totals.miss_count, 1);
    }

    /// TS: "skips providers that report no cache activity"
    #[test]
    fn skips_providers_that_report_no_cache_activity() {
        let a = assistant(Options {
            input: 100_000,
            ..Default::default()
        });
        let b = assistant(Options {
            input: 110_000,
            ..Default::default()
        });
        let totals = compute_cache_waste(&[assistant_entry(&a), assistant_entry(&b)], &Models);
        assert_eq!(totals.missed_tokens, 0.0);
    }
}

mod collect_cache_misses {
    use super::*;

    /// TS: "maps counted misses to their assistant messages by reference"
    #[test]
    fn maps_counted_misses_to_their_assistant_messages_by_reference() {
        let miss_turn = assistant(Options {
            cache_write: 110_000,
            cost: cost_with(0.0, 0.4125),
            timestamp: 120_000,
            ..Default::default()
        });
        let misses = collect_cache_misses(
            &[
                assistant_entry(&turn1()),
                assistant_entry(&turn2()),
                assistant_entry(&miss_turn),
            ],
            &Models,
        );
        assert_eq!(misses.len(), 1);
        assert_eq!(misses[0].0, 2);
        assert_eq!(misses[0].1.missed_tokens, 105_000.0);
    }
}

mod detect_cache_miss_tests {
    use super::*;

    /// TS: "detects a miss on a just-completed message with idle time"
    #[test]
    fn detects_a_miss_on_a_just_completed_message_with_idle_time() {
        let miss_message = assistant(Options {
            cache_write: 110_000,
            cost: cost_with(0.0, 0.4125),
            timestamp: 600_000,
            ..Default::default()
        });
        let miss: Option<CacheMiss> = detect_cache_miss(
            &[assistant_entry(&turn1()), assistant_entry(&turn2())],
            &miss_message,
            &Models,
        );
        let miss = miss.expect("expected a cache miss");
        assert_eq!(miss.missed_tokens, 105_000.0);
        close_to(miss.missed_cost, 0.36225, 5);
        // 600s - 60s，距上次请求。
        assert_eq!(miss.idle_ms, 540_000.0);
        assert!(!miss.model_changed);
    }

    /// TS: "flags model switches on detected misses"
    #[test]
    fn flags_model_switches_on_detected_misses() {
        let other_model = assistant(Options {
            cache_write: 110_000,
            cost: cost_with(0.0, 0.4125),
            model: "other-model",
            timestamp: 120_000,
            ..Default::default()
        });
        let miss = detect_cache_miss(
            &[assistant_entry(&turn1()), assistant_entry(&turn2())],
            &other_model,
            &Models,
        )
        .expect("expected a miss");
        assert_eq!(miss.missed_tokens, 105_000.0);
        assert!(miss.model_changed);
    }

    /// TS: "uses only cache-warm usage entries as cache refreshes"
    #[test]
    fn uses_only_cache_warm_usage_entries_as_cache_refreshes() {
        let miss_message = assistant(Options {
            cache_write: 110_000,
            cost: cost_with(0.0, 0.4125),
            timestamp: 600_000,
            ..Default::default()
        });

        let after_cache_warm = detect_cache_miss(
            &[
                assistant_entry(&turn1()),
                usage_entry("cache_warm", 500_000),
            ],
            &miss_message,
            &Models,
        )
        .expect("miss after cache warm");
        let after_other_usage = detect_cache_miss(
            &[
                assistant_entry(&turn1()),
                usage_entry("custom_operation", 500_000),
            ],
            &miss_message,
            &Models,
        )
        .expect("miss after other usage");

        assert_eq!(after_cache_warm.idle_ms, 100_000.0);
        assert_eq!(after_other_usage.idle_ms, 600_000.0);
    }

    /// TS: "returns undefined for healthy turns"
    #[test]
    fn returns_undefined_for_healthy_turns() {
        let healthy = assistant(Options {
            cache_read: 105_000,
            cache_write: 2_000,
            cost: cost_with(0.0315, 0.0075),
            timestamp: 120_000,
            ..Default::default()
        });
        assert!(
            detect_cache_miss(
                &[assistant_entry(&turn1()), assistant_entry(&turn2())],
                &healthy,
                &Models
            )
            .is_none()
        );
    }

    /// TS: "returns undefined for the first turn of a session"
    #[test]
    fn returns_undefined_for_the_first_turn_of_a_session() {
        assert!(detect_cache_miss(&[], &turn1(), &Models).is_none());
    }
}

/// 回归（评审 #5）：TS 的 scan 判断 `entry.message.role === "assistant"`；宽松解析成
/// `AgentMessage::Custom` 的 assistant 消息（如 `content: null`）同样计入 cache 统计。
///
/// 期望值由 TS 参考实现生成（vitest probe）：
/// `{missedTokens: 2000, missedCost: 0.002, missCount: 1}`。
#[test]
fn counts_cache_misses_on_lenient_custom_assistant_messages() {
    struct NoModels;
    impl ModelPriceSource for NoModels {
        fn get_model(&self, _provider: &str, _model_id: &str) -> Option<ModelPriceInfo> {
            None
        }
    }

    let lines = [
        r#"{"type":"session","version":3,"id":"s","timestamp":"2025-01-01T00:00:00.000Z","cwd":"/tmp"}"#,
        r#"{"type":"usage","id":"w1","parentId":null,"timestamp":"2025-01-01T00:00:00.500Z","kind":"cache_warm","provider":"p","model":"m","usage":{"input":0,"output":0,"cacheRead":100000,"cacheWrite":0,"totalTokens":100000,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}"#,
        r#"{"type":"message","id":"a1","parentId":"w1","timestamp":"2025-01-01T00:00:01.000Z","message":{"role":"assistant","content":null,"provider":"p","model":"m","responseModel":"r","timestamp":1000,"usage":{"input":2000,"output":10,"cacheRead":0,"cacheWrite":0,"totalTokens":2010,"cost":{"input":0.002,"output":0.0001,"cacheRead":0,"cacheWrite":0,"total":0.0021}}}}"#,
    ];
    let entries: Vec<SessionEntry> = parse_session_entries(&lines.join("\n"))
        .into_iter()
        .filter_map(|entry| match entry {
            FileEntry::Entry(entry) => Some(entry),
            FileEntry::Header(_) | FileEntry::Raw(_) => None,
        })
        .collect();

    let totals = compute_cache_waste(&entries, &NoModels);
    assert_eq!(totals.missed_tokens, 2000.0);
    assert_eq!(totals.missed_cost, 0.002);
    assert_eq!(totals.miss_count, 1);
    let misses = collect_cache_misses(&entries, &NoModels);
    assert_eq!(misses.len(), 1);
    assert_eq!(misses[0].0, 1);
    assert_eq!(misses[0].1.missed_tokens, 2000.0);
}

/// 没有目录定价的 `ModelPriceSource`（`getModel` 返回 undefined）。
struct NoModels;

impl ModelPriceSource for NoModels {
    fn get_model(&self, _provider: &str, _model_id: &str) -> Option<ModelPriceInfo> {
        None
    }
}

/// 回归（评审 round 2 #11）：`detectMiss` 的 `Math.min`/`Math.max` 在任一操作数为 `NaN`
/// 时返回 `NaN`（Rust 的 `f64::min`/`f64::max` 会忽略 `NaN`）。畸形 usage/timestamp 的
/// 宽松 assistant 消息因此得到 `NaN` 的 miss 数值，而不是被当成 0。
///
/// 期望值由 TS 参考实现生成（vitest probe：`computeCacheWaste` → `missedTokens: null,
/// missedCost: null, missCount: 2`，JSON 里的 `null` 即 `NaN`）。
#[test]
fn cache_miss_math_propagates_nan_like_javascript() {
    let lines = [
        r#"{"type":"session","version":3,"id":"s","timestamp":"2025-01-01T00:00:00.000Z","cwd":"/tmp"}"#,
        r#"{"type":"usage","id":"w","parentId":null,"timestamp":"2025-01-01T00:00:01.000Z","kind":"cache_warm","provider":"p","model":"m","usage":{"input":0,"output":0,"cacheRead":100000,"cacheWrite":0,"totalTokens":100000,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}"#,
        r#"{"type":"message","id":"a","parentId":"w","timestamp":"2025-01-01T00:00:02.000Z","message":{"role":"assistant","content":null,"provider":"p","model":"m","usage":{"input":2000,"output":10,"cacheRead":0,"cacheWrite":0,"totalTokens":2010,"cost":{"input":0.002,"output":0.0001,"cacheRead":0,"cacheWrite":0,"total":0.0021}}}}"#,
        r#"{"type":"message","id":"b","parentId":"a","timestamp":"2025-01-01T00:00:03.000Z","message":{"role":"assistant","content":null,"provider":"p","model":"m","timestamp":2000,"usage":{"cacheRead":50000,"cost":{"cacheRead":0}}}}"#,
    ];
    let entries: Vec<SessionEntry> = parse_session_entries(&lines.join("\n"))
        .into_iter()
        .filter_map(|entry| match entry {
            FileEntry::Entry(entry) => Some(entry),
            FileEntry::Header(_) | FileEntry::Raw(_) => None,
        })
        .collect();

    let totals = compute_cache_waste(&entries, &NoModels);
    assert!(totals.missed_tokens.is_nan(), "{totals:?}");
    assert!(totals.missed_cost.is_nan(), "{totals:?}");
    assert_eq!(totals.miss_count, 2);

    let misses = collect_cache_misses(&entries, &NoModels);
    assert_eq!(misses.len(), 2);
    // 第一条：usage 完整但 timestamp 缺失 → `Math.max(0, NaN)` = NaN。
    assert_eq!(misses[0].1.missed_tokens, 2000.0);
    assert!(misses[0].1.idle_ms.is_nan());
    // 第二条：cacheRead 有值、input/cacheWrite 缺失 → `Math.min(finite, NaN)` = NaN。
    assert!(misses[1].1.missed_tokens.is_nan());
    assert!(misses[1].1.missed_cost.is_nan());
    assert!(misses[1].1.idle_ms.is_nan());
}

/// TS 的 `scan` 只判断 `entry.type === "compaction" | "branch_summary"`；字段类型畸形、
/// 无法解析成类型化条目（[`SessionEntry::Unknown`]）的条目同样重置扫描，下一轮 prompt
/// 不会被当成重复计费。
#[test]
fn malformed_compaction_and_branch_summary_entries_reset_the_scan() {
    let header = r#"{"type":"session","version":3,"id":"s","timestamp":"2025-01-01T00:00:00.000Z","cwd":"/tmp"}"#;
    let warm = r#"{"type":"usage","id":"w","parentId":null,"timestamp":"2025-01-01T00:00:01.000Z","kind":"cache_warm","provider":"p","model":"m","usage":{"input":0,"output":0,"cacheRead":100000,"cacheWrite":0,"totalTokens":100000,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}"#;
    let miss = |id: &str, parent: &str| {
        format!(
            r#"{{"type":"message","id":"{id}","parentId":"{parent}","timestamp":"2025-01-01T00:00:02.000Z","message":{{"role":"assistant","content":[],"api":"a","provider":"p","model":"m","usage":{{"input":5000,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":5001,"cost":{{"input":0.01,"output":0,"cacheRead":0,"cacheWrite":0,"total":0.01}}}},"stopReason":"stop","timestamp":1000}}}}"#
        )
    };
    let parse = |lines: Vec<String>| -> Vec<SessionEntry> {
        parse_session_entries(&lines.join("\n"))
            .into_iter()
            .filter_map(|entry| match entry {
                FileEntry::Entry(entry) => Some(entry),
                FileEntry::Header(_) | FileEntry::Raw(_) => None,
            })
            .collect()
    };

    // 对照：没有重置条目时，两条 assistant 都是超过噪声阈值的 cache miss。
    let without = parse(vec![
        header.to_string(),
        warm.to_string(),
        miss("a", "w"),
        miss("b", "a"),
    ]);
    let totals = compute_cache_waste(&without, &NoModels);
    assert_eq!(totals.miss_count, 2);
    assert_eq!(totals.missed_tokens, 10_000.0);

    // summary 是数字 → 字段按 JS `String(value)` 宽松承载，条目仍是 Compaction
    // （TS 只判断 `type === "compaction"`；投影读取原始对象）。
    let with_compaction = parse(vec![
        header.to_string(),
        warm.to_string(),
        miss("a", "w"),
        r#"{"type":"compaction","id":"c","parentId":"a","timestamp":"2025-01-01T00:00:03.000Z","summary":5,"firstKeptEntryId":"a","tokensBefore":1}"#.to_string(),
        miss("b", "c"),
    ]);
    assert!(matches!(with_compaction[2], SessionEntry::Compaction(_)));
    let totals = compute_cache_waste(&with_compaction, &NoModels);
    assert_eq!(totals.miss_count, 1, "{totals:?}");
    assert_eq!(totals.missed_tokens, 5000.0);
    assert_eq!(collect_cache_misses(&with_compaction, &NoModels).len(), 1);

    // fromId 是数字 → 类型化 BranchSummaryEntry 解析失败（TS 仍是 branch_summary）。
    let with_branch = parse(vec![
        header.to_string(),
        warm.to_string(),
        miss("a", "w"),
        r#"{"type":"branch_summary","id":"s","parentId":"a","timestamp":"2025-01-01T00:00:03.000Z","fromId":5,"summary":"s"}"#.to_string(),
        miss("b", "s"),
    ]);
    assert!(matches!(with_branch[2], SessionEntry::Unknown(_)));
    let totals = compute_cache_waste(&with_branch, &NoModels);
    assert_eq!(totals.miss_count, 1, "{totals:?}");
    assert_eq!(totals.missed_tokens, 5000.0);
}

fn cold_request(provider: &str, model: &str, prompt: u64) -> SessionEntry {
    let mut message = assistant(Options {
        input: prompt,
        ..Default::default()
    });
    message.provider = provider.into();
    message.model = model.into();
    message.usage.output = 0;
    assistant_entry(&message)
}

fn cold_rates(_: &str, _: &str, _: u64) -> Option<ModelCostRates> {
    Some(ModelCostRates {
        input: 3.0,
        cache_read: 0.5,
        output: 4.0,
        cache_write: 3.0,
    })
}

#[test]
fn cold_switch_is_distinct_from_ideal_and_serializes_in_offline_report() {
    use kiana_session_core::cache_stats::compute_cold_start_attribution;
    use kiana_session_core::usage_summary::UsageSummary;
    let entries = [
        cold_request("p", "a", 100),
        cold_request("p", "a", 160),
        cold_request("p", "b", 200),
    ];
    let ideal = compute_perfect_cache_attribution(&entries, cold_rates);
    assert_eq!(
        (ideal.cache_read_tokens, ideal.re_prefill_tokens),
        (260, 200)
    );
    let cold = compute_cold_start_attribution(&entries, cold_rates);
    assert_eq!(
        (cold.cache_read_tokens, cold.re_prefill_tokens),
        (Some(100), Some(360))
    );
    close_to(
        cold.additional_switch_cost_usd.unwrap(),
        160.0 * 2.5 / 1_000_000.0,
        12,
    );
    assert_eq!(cold.provider_billed_cost_usd, None);
    let report = UsageSummary::from_entries_with_rates(&entries, &Models, None, cold_rates);
    let json: serde_json::Value = serde_json::from_str(&report.to_json_string()).unwrap();
    assert_eq!(json["cacheAttribution"]["ideal"]["cacheReadTokens"], 260);
    assert_eq!(
        json["cacheAttribution"]["coldStart"]["rePrefillTokens"],
        360
    );
    assert!(json["cacheAttribution"]["coldStart"]["providerBilledCostUsd"].is_null());
}

#[test]
fn return_to_prior_model_has_unknown_cache_even_if_prompt_grows() {
    use kiana_session_core::cache_stats::compute_cold_start_attribution;
    let entries = [
        cold_request("p", "a", 100),
        cold_request("p", "b", 160),
        cold_request("p", "a", 200),
    ];
    let cold = compute_cold_start_attribution(&entries, cold_rates);
    assert_eq!(cold.turns[1].cache_read_tokens, Some(0));
    assert_eq!(cold.turns[2].model_changed, Some(true));
    assert_eq!(cold.turns[2].cache_read_tokens, None);
    assert_eq!(cold.cache_read_tokens, None);
    assert_eq!(cold.additional_switch_cost_usd, None);
}

#[test]
fn cold_switch_checks_provider_and_handles_shrink_and_failed_placeholder() {
    use kiana_session_core::cache_stats::compute_cold_start_attribution;
    let mut failed = assistant(Options::default());
    failed.stop_reason = StopReason::Error;
    failed.usage.output = 0;
    let entries = [
        cold_request("p1", "same", 100),
        assistant_entry(&failed),
        cold_request("p1", "same", 70),
        cold_request("p2", "same", 120),
    ];
    let cold = compute_cold_start_attribution(&entries, cold_rates);
    assert_eq!(cold.turns.len(), 3);
    assert_eq!(cold.turns[1].cache_read_tokens, Some(0));
    assert_eq!(cold.turns[2].model_changed, Some(true));
    assert_eq!(
        (cold.cache_read_tokens, cold.re_prefill_tokens),
        (Some(0), Some(290))
    );
    close_to(
        cold.additional_switch_cost_usd.unwrap(),
        70.0 * 2.5 / 1_000_000.0,
        12,
    );
}

#[test]
fn missing_usage_or_price_remains_unknown_and_provider_billing_requires_evidence() {
    use kiana_session_core::cache_stats::compute_cold_start_attribution;
    let mut missing = cold_request("p", "a", 5);
    let SessionEntry::Message(entry) = &mut missing else {
        unreachable!()
    };
    entry.message = AgentMessage::Custom(Box::new(
        serde_json::json!({"role":"assistant", "provider":"p", "model":"a"})
            .as_object()
            .unwrap()
            .clone()
            .into_iter()
            .collect(),
    ));
    let entries = [
        cold_request("p", "a", 100),
        missing,
        cold_request("p", "b", 200),
    ];
    let cold = compute_cold_start_attribution(&entries, cold_rates);
    assert!(cold.turns[1].prompt_tokens.is_none());
    assert!(cold.turns[2].cache_read_tokens.is_none());
    assert!(cold.re_prefill_cost_usd.is_none());
    assert!(cold.provider_billed_cost_usd.is_none());
    let mut partial = cold_request("p", "a", 5);
    let SessionEntry::Message(entry) = &mut partial else {
        unreachable!()
    };
    entry.message = AgentMessage::Custom(Box::new(
        serde_json::json!({
            "role":"assistant", "provider":"p", "model":"a",
            "usage":{"input":100,"cacheWrite":0,"output":0}
        })
        .as_object()
        .unwrap()
        .clone()
        .into_iter()
        .collect(),
    ));
    let absent_cache = compute_cold_start_attribution(&[partial], cold_rates);
    assert_eq!(absent_cache.turns[0].prompt_tokens, None);
    assert_eq!(absent_cache.cache_read_tokens, None);
    assert_eq!(absent_cache.provider_billed_cost_usd, None);
    let unknown_price =
        compute_cold_start_attribution(&[cold_request("p", "a", 100)], |_, _, _| None);
    assert_eq!(unknown_price.re_prefill_tokens, Some(100));
    assert_eq!(unknown_price.re_prefill_cost_usd, None);
    let mut billed = assistant(Options {
        input: 100,
        ..Default::default()
    });
    billed.usage.cost.total = 0.012;
    billed.usage.cost.total_from_provider = Some(true);
    let known = compute_cold_start_attribution(&[assistant_entry(&billed)], cold_rates);
    assert_eq!(known.provider_billed_cost_usd, Some(0.012));
    assert_eq!(
        compute_cold_start_attribution(&[], cold_rates).provider_billed_cost_usd,
        None
    );
}

mod recent_cache_miss {
    use super::*;

    fn miss_after_idle() -> AssistantMessage {
        assistant(Options {
            input: 90_000,
            cache_write: 10_000,
            cost: cost_with(0.0, 0.375),
            timestamp: 400_000,
            ..Default::default()
        })
    }

    #[test]
    fn reports_upstream_ttl_expired_with_idle_time_and_threshold() {
        let miss = recent_cache_miss(
            &[
                assistant_entry(&turn1()),
                assistant_entry(&miss_after_idle()),
            ],
            &Models,
            CACHE_TTL_MS,
        )
        .expect("a recent miss");
        assert_eq!(miss.cause, CacheMissReason::UpstreamTtlExpired);
        assert_eq!(miss.idle_ms, 400_000.0);
        assert_eq!(miss.ttl_ms, CACHE_TTL_MS);
        assert_eq!(miss.timestamp_ms, 400_000.0);
        assert_eq!(miss.missed_tokens, 100_000.0);
        close_to(miss.missed_cost, 0.345, 6);
    }

    #[test]
    fn reports_model_or_prefix_changed_on_model_switch() {
        let other_model = assistant(Options {
            cache_write: 100_000,
            cost: cost_with(0.0, 0.375),
            model: "other-model",
            ..Default::default()
        });
        let miss = recent_cache_miss(
            &[assistant_entry(&turn1()), assistant_entry(&other_model)],
            &Models,
            CACHE_TTL_MS,
        )
        .expect("a recent miss");
        assert_eq!(miss.cause, CacheMissReason::ModelOrPrefixChanged);
    }

    #[test]
    fn reports_provider_miss_when_it_should_have_hit() {
        let missed = assistant(Options {
            input: 105_000,
            timestamp: 60_000,
            ..Default::default()
        });
        let miss = recent_cache_miss(
            &[assistant_entry(&turn1()), assistant_entry(&missed)],
            &Models,
            CACHE_TTL_MS,
        )
        .expect("a recent miss");
        assert_eq!(miss.cause, CacheMissReason::ProviderMiss);
        assert_eq!(miss.missed_tokens, 100_000.0);
    }

    #[test]
    fn reports_compaction_repay_for_the_first_turn_after_a_compaction() {
        let after_reset = assistant(Options {
            cache_write: 20_000,
            cost: cost_with(0.0, 0.075),
            ..Default::default()
        });
        let entries = [
            assistant_entry(&turn1()),
            compaction_entry("c", None, "summary", "x"),
            assistant_entry(&after_reset),
        ];
        let miss = recent_cache_miss(&entries, &Models, CACHE_TTL_MS).expect("a recent miss");
        assert_eq!(miss.cause, CacheMissReason::CompactionRepay);
        assert_eq!(miss.missed_tokens, 20_000.0);

        let later = assistant(Options {
            input: 20_000,
            timestamp: 60_000,
            ..Default::default()
        });
        let mut with_later = entries.to_vec();
        with_later.push(assistant_entry(&later));
        let miss = recent_cache_miss(&with_later, &Models, CACHE_TTL_MS).expect("a recent miss");
        assert_eq!(miss.cause, CacheMissReason::ProviderMiss);
        assert_eq!(miss.timestamp_ms, 60_000.0);
    }

    #[test]
    fn keeps_the_one_hour_threshold_when_the_miss_was_written_with_long_retention() {
        let long = assistant(Options {
            cache_write: 100_000,
            cache_write1h: Some(100_000),
            cost: cost_with(0.0, 0.375),
            ..Default::default()
        });
        let missed = assistant(Options {
            input: 105_000,
            timestamp: 400_000,
            ..Default::default()
        });
        let miss = recent_cache_miss(
            &[assistant_entry(&long), assistant_entry(&missed)],
            &Models,
            CACHE_TTL_MS,
        )
        .expect("a recent miss");
        assert_eq!(miss.cause, CacheMissReason::ProviderMiss);
        assert_eq!(miss.ttl_ms, LONG_CACHE_TTL_MS);
        assert!(miss.ttl_from_snapshot);
    }

    #[test]
    fn uses_the_previous_rounds_retention_not_the_current_miss_write() {
        let short = assistant(Options {
            cache_write: 100_000,
            cache_write1h: Some(0),
            cost: cost_with(0.0, 0.375),
            ..Default::default()
        });
        let missed = assistant(Options {
            input: 105_000,
            cache_write: 5_000,
            cache_write1h: Some(5_000),
            timestamp: 400_000,
            ..Default::default()
        });
        let miss = recent_cache_miss(
            &[assistant_entry(&short), assistant_entry(&missed)],
            &Models,
            CACHE_TTL_MS,
        )
        .expect("a recent miss");
        assert_eq!(miss.cause, CacheMissReason::UpstreamTtlExpired);
        assert_eq!(miss.ttl_ms, CACHE_TTL_MS);
        assert!(miss.ttl_from_snapshot);
    }

    #[test]
    fn stops_the_threshold_snapshot_at_a_compaction_boundary() {
        let long = assistant(Options {
            cache_write: 100_000,
            cache_write1h: Some(100_000),
            cost: cost_with(0.0, 0.375),
            ..Default::default()
        });
        let after_compaction = assistant(Options {
            input: 105_000,
            timestamp: 400_000,
            ..Default::default()
        });
        let entries = [
            assistant_entry(&long),
            compaction_entry("c", None, "summary", "x"),
            assistant_entry(&after_compaction),
        ];
        let miss = recent_cache_miss(&entries, &Models, CACHE_TTL_MS).expect("a recent miss");
        assert_eq!(miss.cause, CacheMissReason::CompactionRepay);
        assert_eq!(miss.ttl_ms, CACHE_TTL_MS);
        assert!(!miss.ttl_from_snapshot);
    }

    #[test]
    fn reports_none_for_healthy_sessions() {
        assert_eq!(
            recent_cache_miss(
                &[assistant_entry(&turn1()), assistant_entry(&turn2())],
                &Models,
                CACHE_TTL_MS,
            ),
            None
        );
    }
}

mod stale_cache_estimate {
    use super::*;

    #[test]
    fn only_offers_an_estimate_for_a_long_idle_context() {
        assert!(stale_cache_estimate(299_999.0, 300_000.0, 40_000, 3.0).is_none());
        assert!(stale_cache_estimate(400_000.0, 300_000.0, 31_999, 3.0).is_none());
        let estimate =
            stale_cache_estimate(300_000.0, 300_000.0, STALE_CACHE_MIN_CONTEXT_TOKENS, 3.0)
                .expect("at the threshold");
        close_to(estimate.estimate_usd, 0.096, 6);
    }

    #[test]
    fn the_notice_marks_the_amount_as_an_estimate() {
        let estimate = stale_cache_estimate(400_000.0, 300_000.0, 40_000, 3.0).unwrap();
        close_to(estimate.estimate_usd, 0.12, 6);
        let notice = estimate.notice();
        assert!(notice.contains("$0.12"));
        assert!(notice.contains("估算"));
        assert!(notice.contains("先压缩再发送"));
    }
}
