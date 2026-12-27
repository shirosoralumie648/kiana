//! loop guard 单元测试：每个检测器的 Warn/Stop 阈值与误报边界。

use indexmap::IndexMap;
use kiana_agent_core::loop_guard::{
    DetectorThreshold, LoopDetectorKind, LoopGuard, LoopGuardConfig, LoopGuardOutcome,
    canonical_json, repeat_key,
};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantRole, TextContent, TextKind, ThinkingContent,
    ThinkingKind, ToolCall, ToolCallKind,
};
use serde_json::{Value, json};

fn args(value: Value) -> IndexMap<String, Value> {
    match value {
        Value::Object(map) => map.into_iter().collect(),
        other => panic!("expected object, got {other}"),
    }
}

fn tool_call(name: &str, arguments: IndexMap<String, Value>) -> AssistantContentBlock {
    AssistantContentBlock::ToolCall(ToolCall {
        kind_tool_call: ToolCallKind::ToolCall,
        id: format!("call-{name}"),
        name: name.to_string(),
        arguments,
        thought_signature: None,
        namespace: None,
        arguments_error: None,
    })
}

fn assistant(blocks: Vec<AssistantContentBlock>) -> AssistantMessage {
    AssistantMessage {
        role: AssistantRole::Assistant,
        content: blocks,
        api: "test".to_string(),
        provider: "test".to_string(),
        model: "test".to_string(),
        ..Default::default()
    }
}

fn text_block(text: &str) -> AssistantContentBlock {
    AssistantContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: text.to_string(),
        text_signature: None,
    })
}

fn thinking_block(text: &str) -> AssistantContentBlock {
    AssistantContentBlock::Thinking(ThinkingContent {
        kind_thinking: ThinkingKind::Thinking,
        thinking: text.to_string(),
        thinking_signature: None,
        redacted: None,
    })
}

fn only(kind: LoopDetectorKind, reminder_at: u32, stop_at: u32) -> LoopGuardConfig {
    let mut config = LoopGuardConfig::default();
    // 抬高其它检测器，避免测试互相干扰。
    for key in LoopGuardConfig::default_thresholds().keys() {
        config
            .thresholds
            .insert(*key, DetectorThreshold::new(10_000, 20_000));
    }
    config
        .thresholds
        .insert(kind, DetectorThreshold::new(reminder_at, stop_at));
    config
}

#[test]
fn repeat_key_is_canonical_and_ignores_description_and_display() {
    let left = args(json!({
        "a": 1,
        "b": {"y": 2, "x": 1},
        "description": "first",
        "display": "show first"
    }));
    let right = args(json!({
        "display": "show second",
        "b": {"x": 1, "y": 2},
        "a": 1,
        "description": "second"
    }));
    assert_eq!(repeat_key("edit", &left), repeat_key("edit", &right));
    assert_ne!(repeat_key("edit", &left), repeat_key("write", &left));
    assert_eq!(
        canonical_json(&json!({"b": 1, "a": [3, {"d": 4, "c": 3}]})),
        "{\"a\":[3,{\"c\":3,\"d\":4}],\"b\":1}"
    );
}

#[test]
fn consecutive_tool_calls_warn_at_three_and_final_warn_at_five_stop_at_six() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::ConsecutiveToolCalls, 3, 5));
    let arguments = args(json!({"command": "echo hi"}));
    assert_eq!(
        guard.observe_tool_call("bash", &arguments),
        LoopGuardOutcome::Continue
    );
    assert_eq!(
        guard.observe_tool_call("bash", &arguments),
        LoopGuardOutcome::Continue
    );
    let third = guard.observe_tool_call("bash", &arguments);
    assert!(matches!(third, LoopGuardOutcome::Warn(detection) if detection.count == 3));
    let reminder = guard.take_reminder().expect("tool repetition reminder");
    assert!(reminder.contains("Use the result you already have"));
    assert!(guard.take_reminder().is_none());
    guard.observe_tool_call("bash", &arguments);
    let fifth = guard.observe_tool_call("bash", &arguments);
    assert!(matches!(fifth, LoopGuardOutcome::Warn(_)), "{fifth:?}");
    let final_reminder = guard
        .take_reminder()
        .expect("final warning before hard stop");
    assert!(final_reminder.contains("WILL be stopped the next time it repeats"));
    let sixth = guard.observe_tool_call("bash", &arguments);
    assert!(matches!(sixth, LoopGuardOutcome::Stop(detection) if detection.count == 6));
    assert!(guard.stopped().is_some());
}

#[test]
fn global_repetition_warns_without_consecutive_calls() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::GlobalRepeatedToolCalls, 4, 99));
    let repeated = args(json!({"path": "a.txt"}));
    let mut last = LoopGuardOutcome::Continue;
    for index in 0..4 {
        last = guard.observe_tool_call("read", &repeated);
        // 中间插入不同调用，保证不是连续重复。
        if index + 1 < 4 {
            guard.observe_tool_call("read", &args(json!({"path": format!("other-{index}.txt")})));
        }
    }
    assert!(matches!(
        last,
        LoopGuardOutcome::Warn(detection)
            if detection.kind == LoopDetectorKind::GlobalRepeatedToolCalls && detection.count == 4
    ));
}

#[test]
fn alternating_calls_warn_after_two_cycles() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::AlternatingToolCalls, 2, 5));
    let a = args(json!({"path": "a"}));
    let b = args(json!({"command": "b"}));
    assert_eq!(
        guard.observe_tool_call("read", &a),
        LoopGuardOutcome::Continue
    );
    assert_eq!(
        guard.observe_tool_call("bash", &b),
        LoopGuardOutcome::Continue
    );
    guard.observe_tool_call("read", &a);
    let fourth = guard.observe_tool_call("bash", &b);
    assert!(matches!(fourth, LoopGuardOutcome::Warn(detection) if detection.count >= 2));
    let reminder = guard.take_reminder().expect("alternating tools reminder");
    assert!(reminder.contains("`read` and `bash`"));
    assert!(reminder.contains("Review the results of both calls"));
}

#[test]
fn read_file_loop_ignores_advancing_ranges() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::ReadFileLoop, 3, 5));
    for start in 1..=12 {
        assert_eq!(
            guard.observe_tool_call("read", &args(json!({"path": "large.rs", "offset": start}))),
            LoopGuardOutcome::Continue,
        );
    }
    guard.clear_history();
    for start in 1..=12 {
        assert_eq!(
            guard.observe_tool_call(
                "read",
                &args(json!({"path": "large.rs", "offset": start, "limit": 20}))
            ),
            LoopGuardOutcome::Continue,
        );
    }
    guard.clear_history();
    for start in 1..=12 {
        assert_eq!(
            guard.observe_tool_call(
                "read_file",
                &args(json!({"path": "large.rs", "start_line": start, "end_line": start + 19}))
            ),
            LoopGuardOutcome::Continue,
        );
    }
}

#[test]
fn read_file_loop_counts_equivalent_and_contained_ranges() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::ReadFileLoop, 3, 5));
    let whole = args(json!({"path": "src/main.rs", "offset": 1, "limit": 20}));
    let same = args(json!({"file_path": "src/main.rs", "start_line": 1, "end_line": 20}));
    let contained = args(json!({"path": "src/main.rs", "start_line": 2, "end_line": 19}));
    assert_eq!(
        guard.observe_tool_call("read", &whole),
        LoopGuardOutcome::Continue
    );
    assert_eq!(
        guard.observe_tool_call("read_file", &same),
        LoopGuardOutcome::Continue
    );
    let third = guard.observe_tool_call("read_file", &contained);
    assert!(matches!(third, LoopGuardOutcome::Warn(detection) if detection.count == 3));
    guard.observe_tool_call("read_file", &contained);
    assert!(matches!(
        guard.observe_tool_call("read_file", &contained),
        LoopGuardOutcome::Warn(_)
    ));
    let sixth = guard.observe_tool_call("read_file", &contained);
    assert!(matches!(sixth, LoopGuardOutcome::Stop(detection) if detection.count == 6));
}

#[test]
fn read_file_loop_ignores_different_paths() {
    let mut different = LoopGuard::new(only(LoopDetectorKind::ReadFileLoop, 2, 8));
    assert_eq!(
        different.observe_tool_call("read", &args(json!({"path": "a.rs"}))),
        LoopGuardOutcome::Continue
    );
    assert_eq!(
        different.observe_tool_call("read", &args(json!({"path": "b.rs"}))),
        LoopGuardOutcome::Continue
    );
    assert!(different.take_reminder().is_none());
}

#[test]
fn shell_stagnation_requires_identical_output() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::ShellStagnation, 2, 4));
    let command = args(json!({"command": "kubectl get pods"}));
    guard.observe_tool_call("bash", &command);
    let second = guard.observe_tool_call("bash", &command);
    // 输出变化：不触发 shell stagnation（等同于 stateful poll 有进展）。
    assert_eq!(
        guard.observe_tool_result("bash", &command, "pod A Running", false),
        LoopGuardOutcome::Continue
    );
    assert_eq!(second, LoopGuardOutcome::Continue);
    guard.observe_tool_call("bash", &command);
    let outcome = guard.observe_tool_result("bash", &command, "pod A Terminating", false);
    assert_eq!(outcome, LoopGuardOutcome::Continue);
    assert!(guard.take_reminder().is_none());

    // 完全相同的输出：第 2 次提醒、第 4 次停止。
    let mut stagnant = LoopGuard::new(only(LoopDetectorKind::ShellStagnation, 2, 4));
    stagnant.observe_tool_call("bash", &command);
    let first = stagnant.observe_tool_result("bash", &command, "unchanged", false);
    assert_eq!(first, LoopGuardOutcome::Continue);
    stagnant.observe_tool_call("bash", &command);
    let second = stagnant.observe_tool_result("bash", &command, "unchanged", false);
    assert!(matches!(second, LoopGuardOutcome::Warn(detection) if detection.count == 2));
}

#[test]
fn action_stagnation_reminds_about_verified_capability_limits() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::ActionStagnation, 2, 4));
    let arguments = args(json!({"event": "weekly review"}));
    guard.observe_tool_call("list_events", &arguments);
    assert_eq!(
        guard.observe_tool_result("list_events", &arguments, "event found", false),
        LoopGuardOutcome::Continue
    );
    guard.observe_tool_call("list_events", &arguments);
    let outcome = guard.observe_tool_result("list_events", &arguments, "event found", false);
    assert!(matches!(outcome, LoopGuardOutcome::Warn(detection) if detection.count == 2));

    let reminder = guard.take_reminder().expect("stagnation reminder");
    assert!(reminder.contains("A successful read-only lookup does not make a change"));
    assert!(reminder.contains("write-capable tool or approved route"));
    assert!(reminder.contains("pending approval is not proof that no path exists"));
    assert!(reminder.contains("what remains unchanged"));
}

#[test]
fn invalid_arguments_and_execution_failures_are_separate_detectors() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::InvalidArgumentRepeat, 2, 3));
    let arguments = args(json!({"path": 1}));
    guard.observe_tool_call("read", &arguments);
    let first = guard.observe_tool_result(
        "read",
        &arguments,
        "invalid arguments: path must be a string",
        true,
    );
    assert_eq!(first, LoopGuardOutcome::Continue);
    guard.observe_tool_call("read", &arguments);
    let second = guard.observe_tool_result(
        "read",
        &arguments,
        "invalid arguments: path must be a string",
        true,
    );
    assert!(matches!(second, LoopGuardOutcome::Warn(_)));
    let reminder = guard.take_reminder().expect("invalid arguments reminder");
    assert!(reminder.contains("Check the tool's required fields and parameter types"));

    let mut failures = LoopGuard::new(only(LoopDetectorKind::ExecutionFailureRepeat, 2, 3));
    for _ in 0..2 {
        failures.observe_tool_call("bash", &args(json!({"command": "false"})));
        let outcome = failures.observe_tool_result(
            "bash",
            &args(json!({"command": "false"})),
            "command failed",
            true,
        );
        if matches!(outcome, LoopGuardOutcome::Warn(_)) {
            let reminder = failures
                .take_reminder()
                .expect("execution failure reminder");
            assert!(reminder.contains("Read the error and address its cause"));
            return;
        }
    }
    panic!("execution failure repetition did not warn");
}

#[test]
fn tool_result_detectors_follow_the_first_call_across_tool_batches() {
    use LoopDetectorKind::{
        ActionStagnation, ExecutionFailureRepeat, InvalidArgumentRepeat, ShellStagnation,
    };

    for (kind, tool, output, is_error) in [
        (ShellStagnation, "bash", "not ready", false),
        (ActionStagnation, "edit", "no changes", false),
        (
            InvalidArgumentRepeat,
            "search",
            "missing required property",
            true,
        ),
        (ExecutionFailureRepeat, "edit", "operation failed", true),
    ] {
        let target = args(json!({"target": "project"}));
        let mut guard = LoopGuard::new(only(kind, 2, 3));
        for index in 0..4 {
            let companion = args(json!({"path": format!("different-{index}.rs")}));
            let reply = assistant(vec![
                tool_call(tool, target.clone()),
                tool_call("read", companion.clone()),
            ]);
            let observed = guard.observe_assistant(&reply);
            if index < 3 {
                assert_eq!(observed, LoopGuardOutcome::Continue);
            }
            let outcome =
                observed.merge(guard.observe_tool_result(tool, &target, output, is_error));
            match index {
                0 => assert_eq!(outcome, LoopGuardOutcome::Continue),
                1 | 2 => assert!(
                    matches!(&outcome, LoopGuardOutcome::Warn(detection) if detection.kind == kind && (detection.count == 2 || detection.count == 3)),
                    "{outcome:?}"
                ),
                _ => assert!(
                    matches!(&outcome, LoopGuardOutcome::Stop(detection) if detection.kind == kind && (detection.count == 3 || detection.count == 4)),
                    "{outcome:?}"
                ),
            }
            guard.observe_tool_result("read", &companion, "contents", false);
        }
    }
}

#[test]
fn tool_result_streak_ends_when_an_entire_batch_omits_the_call() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::ActionStagnation, 2, 3));
    let target = args(json!({"path": "file.rs"}));
    for calls in [
        vec![
            tool_call("edit", target.clone()),
            tool_call("read", args(json!({"path": "first.rs"}))),
        ],
        vec![tool_call("read", args(json!({"path": "second.rs"})))],
        vec![
            tool_call("read", args(json!({"path": "third.rs"}))),
            tool_call("edit", target.clone()),
        ],
    ] {
        let reply = assistant(calls);
        assert_eq!(guard.observe_assistant(&reply), LoopGuardOutcome::Continue);
        for block in reply.content {
            let AssistantContentBlock::ToolCall(call) = block else {
                panic!("expected tool call")
            };
            assert_eq!(
                guard.observe_tool_result(&call.name, &call.arguments, "unchanged", false),
                LoopGuardOutcome::Continue
            );
        }
    }
}

#[test]
fn different_edits_and_reads_do_not_warn() {
    let mut guard = LoopGuard::new(LoopGuardConfig::default());
    let mut outcome = LoopGuardOutcome::Continue;
    for index in 0..20 {
        let edit = args(json!({
            "path": format!("src/file-{index}.rs"),
            "oldText": format!("old-{index}"),
            "newText": format!("new-{index}")
        }));
        outcome = outcome.merge(guard.observe_tool_call("edit", &edit));
        outcome = outcome.merge(guard.observe_tool_result("edit", &edit, "ok", false));
        let read = args(json!({"path": format!("src/file-{index}.rs")}));
        outcome = outcome.merge(guard.observe_tool_call("read", &read));
        outcome = outcome.merge(guard.observe_tool_result("read", &read, "contents", false));
    }
    assert_eq!(outcome, LoopGuardOutcome::Continue);
    assert!(guard.take_reminder().is_none());
    assert!(guard.stopped().is_none());
}

#[test]
fn repeated_thought_and_content_chanting_warn() {
    let mut thoughts = LoopGuard::new(only(LoopDetectorKind::RepeatedThought, 2, 3));
    let message = assistant(vec![thinking_block("I should check the logs again")]);
    assert_eq!(
        thoughts.observe_assistant(&message),
        LoopGuardOutcome::Continue
    );
    let second = thoughts.observe_assistant(&message);
    assert!(matches!(second, LoopGuardOutcome::Warn(_)));

    let mut chanting = LoopGuard::new(only(LoopDetectorKind::ContentChanting, 3, 10));
    let repeated = "The build is still running. ".repeat(4);
    let mut outcome = LoopGuardOutcome::Continue;
    for _ in 0..4 {
        outcome =
            outcome.merge(chanting.observe_assistant(&assistant(vec![text_block(&repeated)])));
    }
    assert!(matches!(
        outcome,
        LoopGuardOutcome::Warn(_) | LoopGuardOutcome::Stop(_)
    ));
}

#[test]
fn repeated_thought_requires_consecutive_thinking_messages() {
    // 中间夹一条没有 thinking 的 assistant 消息时，思考不再“连续”，不能累计到硬停。
    let mut guard = LoopGuard::new(only(LoopDetectorKind::RepeatedThought, 2, 3));
    let with_thinking = assistant(vec![thinking_block("I should check the logs again")]);
    let without_thinking = assistant(vec![text_block("Running the command now.")]);
    for _ in 0..3 {
        assert_eq!(
            guard.observe_assistant(&with_thinking),
            LoopGuardOutcome::Continue
        );
        assert_eq!(
            guard.observe_assistant(&without_thinking),
            LoopGuardOutcome::Continue
        );
    }
    assert!(guard.stopped().is_none());
}

#[test]
fn markdown_structure_and_fenced_code_do_not_trigger_chanting() {
    // 参考实现会在代码块与表格/列表/标题/引用/分隔线上重置统计；否则模型正常输出的
    // 重复排版（大段代码、分隔线、列表模板）会被误判成内容复读。
    let mut guard = LoopGuard::new(only(LoopDetectorKind::ContentChanting, 3, 10));
    let divider = "=".repeat(120);
    let list = "- item one\n- item two\n".repeat(20);
    for index in 0..12 {
        // 代码块内部重复，但围栏外的说明文字每次不同，避免说明文字自身构成复读。
        let fenced = format!(
            "Here is log number {index}:\n```\n{}\n```\n",
            "repeated-line-with-payload\n".repeat(30)
        );
        for text in [&fenced, &divider, &list] {
            assert_eq!(
                guard.observe_assistant(&assistant(vec![text_block(text)])),
                LoopGuardOutcome::Continue,
                "markdown-structural content must not be treated as chanting"
            );
        }
    }
    assert!(guard.take_reminder().is_none());
}

#[test]
fn repeated_short_chinese_passages_do_not_form_full_character_windows() {
    for (kind, passage_len, repetitions) in [
        (LoopDetectorKind::ContentChanting, 22, 6),
        (LoopDetectorKind::LongCycleRepetition, 54, 2),
    ] {
        let mut guard = LoopGuard::new(only(kind, repetitions, repetitions));
        let phrase: String = (0..passage_len)
            .map(|offset| char::from_u32(0x4e00 + offset).unwrap())
            .collect();
        for repetition in 0..repetitions {
            let unique_context: String = (0..21)
                .map(|offset| char::from_u32(0x5000 + 21 * repetition + offset).unwrap())
                .collect();
            assert_eq!(
                guard.observe_assistant(&assistant(vec![text_block(&format!(
                    "{unique_context}{phrase}"
                ))])),
                LoopGuardOutcome::Continue,
                "the repeated phrase alone is below the window size for {kind:?}"
            );
        }
    }
}

#[test]
fn chanting_counts_full_mixed_width_windows_after_history_trim() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::ContentChanting, 2, 3));
    let distinctive_prefix: String = (0..8_000)
        .map(|offset| char::from_u32(0x4e00 + offset).unwrap())
        .collect();
    let chunk = format!("abc{}🦀", "迭".repeat(60));
    assert_eq!(chunk.chars().count(), 64);

    let first = format!("{distinctive_prefix}{chunk}");
    assert_eq!(
        guard.observe_assistant(&assistant(vec![text_block(&first)])),
        LoopGuardOutcome::Continue
    );
    let repeated = assistant(vec![text_block(&chunk)]);
    assert!(matches!(
        guard.observe_assistant(&repeated),
        LoopGuardOutcome::Warn(detection)
            if detection.count == 2 && detection.message.contains("64-char chunk")
    ));
    let reminder = guard.take_reminder().expect("content repetition reminder");
    assert!(reminder.contains("Continue from the last new point"));
    assert!(matches!(
        guard.observe_assistant(&repeated),
        LoopGuardOutcome::Stop(detection)
            if detection.count == 3 && detection.message.contains("64-char chunk")
    ));
}

#[test]
fn long_cycle_repetition_warns_on_second_verbatim_block() {
    let mut config = LoopGuardConfig::default();
    config.thresholds.insert(
        LoopDetectorKind::ContentChanting,
        DetectorThreshold::new(10_000, 20_000),
    );
    config.thresholds.insert(
        LoopDetectorKind::LongCycleRepetition,
        DetectorThreshold::new(2, 4),
    );
    let mut guard = LoopGuard::new(config);
    let block: String = (0..20)
        .map(|index| format!("line {index} with a distinctive payload\n"))
        .collect();
    guard.observe_assistant(&assistant(vec![text_block(&block)]));
    let second = guard.observe_assistant(&assistant(vec![text_block(&block)]));
    assert!(matches!(
        second,
        LoopGuardOutcome::Warn(_) | LoopGuardOutcome::Stop(_)
    ));
}

#[test]
fn long_cycle_detects_repeated_chinese_at_an_unaligned_byte_offset() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::LongCycleRepetition, 2, 4));
    let block: String = (0..161)
        .map(|offset| char::from_u32(0x4e00 + offset).unwrap())
        .collect();
    assert!(!block.is_char_boundary(block.len() - 160));
    let reply = assistant(vec![text_block(&block)]);
    assert_eq!(guard.observe_assistant(&reply), LoopGuardOutcome::Continue);
    assert!(matches!(
        guard.observe_assistant(&reply),
        LoopGuardOutcome::Warn(detection)
            if detection.count == 2 && detection.message.contains("161-char block")
    ));
    assert_eq!(guard.observe_assistant(&reply), LoopGuardOutcome::Continue);
    assert!(
        matches!(guard.observe_assistant(&reply), LoopGuardOutcome::Stop(detection) if detection.count == 4)
    );
}

#[test]
fn turn_tool_call_limit_honors_configured_thresholds() {
    let mut config = LoopGuardConfig::default();
    config.thresholds.insert(
        LoopDetectorKind::TurnToolCallLimit,
        DetectorThreshold::new(3, 5),
    );
    let mut guard = LoopGuard::new(config);
    let calls = |count: u32| -> Vec<AssistantContentBlock> {
        (0..count)
            .map(|index| tool_call("read", args(json!({"path": format!("{index}.txt")}))))
            .collect()
    };
    assert!(matches!(
        guard.observe_assistant(&assistant(calls(3))),
        LoopGuardOutcome::Warn(_)
    ));
    // 恰好等于 stop_at 也必须硬停（「达到」而非「超过」）。
    assert!(matches!(
        guard.observe_assistant(&assistant(calls(5))),
        LoopGuardOutcome::Stop(_)
    ));
}

#[test]
fn zero_turn_tool_limit_does_not_stop_text_only_replies() {
    let config = LoopGuardConfig {
        soft_tool_calls_per_turn: 0,
        ..LoopGuardConfig::default()
    };
    let mut guard = LoopGuard::new(config);
    let outcome = guard.observe_assistant(&assistant(vec![text_block("hello")]));
    let one = assistant(vec![tool_call("read", args(json!({"path":"a"})))]);
    assert!(!matches!(
        guard.observe_assistant(&one),
        LoopGuardOutcome::Stop(_)
    ));
    assert!(matches!(outcome, LoopGuardOutcome::Continue), "{outcome:?}");
}

#[test]
fn turn_tool_call_limit_warns_and_stops() {
    let config = LoopGuardConfig {
        soft_tool_calls_per_turn: 2,
        hard_tool_call_multiplier: 3,
        ..LoopGuardConfig::default()
    };
    let mut guard = LoopGuard::new(config);
    let calls: Vec<AssistantContentBlock> = (0..3)
        .map(|index| tool_call("read", args(json!({"path": format!("{index}.txt")}))))
        .collect();
    let outcome = guard.observe_assistant(&assistant(calls));
    assert!(matches!(outcome, LoopGuardOutcome::Warn(_)));

    let calls: Vec<AssistantContentBlock> = (0..7)
        .map(|index| tool_call("read", args(json!({"path": format!("{index}.txt")}))))
        .collect();
    let outcome = guard.observe_assistant(&assistant(calls));
    assert!(matches!(outcome, LoopGuardOutcome::Stop(_)));
}

#[test]
fn ci_in_progress_polls_ten_times_then_succeeds_without_stopping() {
    let mut guard = LoopGuard::new(LoopGuardConfig::default());
    let ci = args(json!({"command": "check-ci-status --json status"}));
    let mut outcome = LoopGuardOutcome::Continue;
    for _ in 0..10 {
        outcome = outcome.merge(guard.observe_tool_call("bash", &ci));
        outcome = outcome.merge(guard.observe_tool_result(
            "bash",
            &ci,
            r#"{"status":"in_progress"}"#,
            false,
        ));
    }
    assert!(
        !outcome.is_stop(),
        "polling CI must not hard-stop: {outcome:?}"
    );
    outcome = outcome.merge(guard.observe_tool_call("bash", &ci));
    outcome = outcome.merge(guard.observe_tool_result(
        "bash",
        &ci,
        r#"{"status":"completed","conclusion":"success"}"#,
        false,
    ));
    assert_eq!(outcome, LoopGuardOutcome::Continue);
    assert!(guard.stopped().is_none());
    if let Some(reminder) = guard.take_reminder() {
        assert!(reminder.contains("background: true"), "{reminder}");
    }
}

#[test]
fn thirty_edits_between_same_silent_command_never_stop() {
    let mut guard = LoopGuard::new(LoopGuardConfig::default());
    let command = args(json!({"command": "make test"}));
    for index in 0..30 {
        let edit = args(
            json!({"path": "src/lib.rs", "oldText": format!("{index}"), "newText": format!("{}", index + 1)}),
        );
        guard.observe_tool_call("edit", &edit);
        assert_eq!(
            guard.observe_tool_result("edit", &edit, "Updated src/lib.rs", false),
            LoopGuardOutcome::Continue
        );
        guard.observe_tool_call("bash", &command);
        assert_eq!(
            guard.observe_tool_result("bash", &command, "", false),
            LoopGuardOutcome::Continue
        );
    }
    assert!(guard.stopped().is_none());
}

#[test]
fn reset_for_new_run_lets_user_continue_the_same_action_without_immediate_stop() {
    let mut guard = LoopGuard::new(only(LoopDetectorKind::ConsecutiveToolCalls, 2, 3));
    let command = args(json!({"command": "make check"}));
    let mut stopped = false;
    for _ in 0..5 {
        if guard.observe_tool_call("bash", &command).is_stop() {
            stopped = true;
            break;
        }
        guard.observe_tool_result("bash", &command, "failed again", true);
    }
    assert!(stopped, "unchanged repeat must eventually hard-stop");
    let stopped_info = guard.stopped().cloned().expect("stopped info");
    assert_eq!(
        stopped_info.action_summary.as_deref(),
        Some("bash(make check)")
    );
    guard.reset_for_new_run();
    guard.reset_for_new_run();
    assert!(guard.stopped().is_none());
    for _ in 0..4 {
        let outcome = guard.observe_tool_call("bash", &command);
        assert_eq!(
            outcome,
            LoopGuardOutcome::Continue,
            "user-approved continue must not immediately stop"
        );
        guard.observe_tool_result("bash", &command, "failed again", true);
    }
    assert!(guard.stopped().is_none());
}

#[test]
fn stuck_in_progress_polling_expires_after_grace_and_stops() {
    let mut guard = LoopGuard::new(LoopGuardConfig::default());
    let ci = args(json!({"command": "check-ci-status --json status"}));
    let mut stopped_at = None;
    for call in 1..=40 {
        if guard.observe_tool_call("bash", &ci).is_stop() {
            stopped_at = Some(call);
            break;
        }
        if guard
            .observe_tool_result("bash", &ci, r#"{"status":"in_progress"}"#, false)
            .is_stop()
        {
            stopped_at = Some(call);
            break;
        }
    }
    let stopped_at = stopped_at.expect("a stuck in_progress poll must eventually stop");
    assert!(
        stopped_at > 20 && stopped_at <= 30,
        "20-call polling grace must expire instead of being replenished: stopped at call {stopped_at}"
    );
    let detection = guard.stopped().expect("stop detection");
    assert_eq!(detection.tool_name.as_deref(), Some("bash"));
}

#[test]
fn empty_apply_patch_result_does_not_reset_loop_detection() {
    let mut guard = LoopGuard::new(LoopGuardConfig::default());
    let patch = args(json!({"input": "*** Begin Patch\n*** End Patch"}));
    let mut stopped_at = None;
    for call in 1..=10 {
        if guard.observe_tool_call("apply_patch", &patch).is_stop() {
            stopped_at = Some(call);
            break;
        }
        if guard
            .observe_tool_result("apply_patch", &patch, "No files were modified.", false)
            .is_stop()
        {
            stopped_at = Some(call);
            break;
        }
    }
    let stopped_at = stopped_at.expect("empty apply_patch repeats must still be detected");
    assert!(
        stopped_at <= 6,
        "empty apply_patch is not progress: stopped at call {stopped_at}"
    );
}

#[test]
fn continue_exemption_is_consumed_once_per_repeated_action() {
    let mut guard = LoopGuard::new(LoopGuardConfig::default());
    let command = args(json!({"command": "make check"}));
    let mut stopped = false;
    for _ in 0..10 {
        if guard.observe_tool_call("bash", &command).is_stop() {
            stopped = true;
            break;
        }
        if guard
            .observe_tool_result("bash", &command, "same output", false)
            .is_stop()
        {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "unchanged repeat must eventually hard-stop");
    guard.reset_for_new_run();
    assert!(guard.stopped().is_none());

    // 调用检测器（Consecutive/Global）和结果检测器（ShellStagnation）共用
    // repeat_key；一次重复动作只应消耗一次豁免，所以“继续”后的 8 次重复都应放行。
    for repeat in 1..=8 {
        let call_outcome = guard.observe_tool_call("bash", &command);
        assert_eq!(
            call_outcome,
            LoopGuardOutcome::Continue,
            "continue must allow repeated call {repeat}"
        );
        let result_outcome = guard.observe_tool_result("bash", &command, "same output", false);
        assert_eq!(
            result_outcome,
            LoopGuardOutcome::Continue,
            "continue must allow repeated result {repeat}"
        );
        assert!(
            guard.stopped().is_none(),
            "continue must not stop before 8 repeats (stopped at repeat {repeat})"
        );
    }

    let mut stopped_after = None;
    for repeat in 9..=15 {
        if guard.observe_tool_call("bash", &command).is_stop() {
            stopped_after = Some(repeat);
            break;
        }
        if guard
            .observe_tool_result("bash", &command, "same output", false)
            .is_stop()
        {
            stopped_after = Some(repeat);
            break;
        }
    }
    assert!(
        stopped_after.is_some_and(|repeat| repeat <= 15),
        "the 8-use exemption must stay finite"
    );
}
