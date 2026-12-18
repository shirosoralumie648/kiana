//! 把设置中的检测器名称和阈值转换为 Agent 循环保护配置。

use super::*;

/// 读取 `settings.loopGuard`，保留显式的开关和阈值。
///
/// 支持 `enabled`、`stopOnDetection`、`softToolCallsPerTurn`、
/// `hardToolCallMultiplier`、`globalWindow`、`thresholds`（
/// `{ consecutiveToolCalls: { reminderAt, stopAt }, ... }`）和连续工具调用的简写 `stopAt`。
/// 未知字段忽略，类型不符时用默认值。
pub(super) fn loop_guard_config_from_settings(
    settings: &kiana_config::settings::schema::Settings,
) -> Option<LoopGuardConfig> {
    let object = settings.extra.get("loopGuard")?.as_object()?;
    let mut config = LoopGuardConfig::default();
    if let Some(enabled) = object.get("enabled").and_then(serde_json::Value::as_bool) {
        config.enabled = enabled;
    }
    if let Some(stop) = object
        .get("stopOnDetection")
        .and_then(serde_json::Value::as_bool)
    {
        config.stop_on_detection = stop;
    }
    if let Some(value) = object
        .get("softToolCallsPerTurn")
        .and_then(serde_json::Value::as_u64)
    {
        config.soft_tool_calls_per_turn = value as u32;
    }
    if let Some(value) = object
        .get("hardToolCallMultiplier")
        .and_then(serde_json::Value::as_u64)
    {
        config.hard_tool_call_multiplier = value as u32;
    }
    if let Some(value) = object
        .get("globalWindow")
        .and_then(serde_json::Value::as_u64)
    {
        config.global_window = value as usize;
    }
    if let Some(stop_at) = object
        .get("stopAt")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
    {
        let kind = LoopDetectorKind::ConsecutiveToolCalls;
        let reminder_at = config.thresholds[&kind].reminder_at;
        config
            .thresholds
            .insert(kind, DetectorThreshold::new(reminder_at, stop_at));
    }
    if let Some(thresholds) = object
        .get("thresholds")
        .and_then(serde_json::Value::as_object)
    {
        for (name, threshold) in thresholds {
            let Some(kind) = loop_detector_kind_from_str(name) else {
                continue;
            };
            let reminder = threshold
                .get("reminderAt")
                .and_then(serde_json::Value::as_u64);
            let stop = threshold.get("stopAt").and_then(serde_json::Value::as_u64);
            if let (Some(reminder), Some(stop)) = (reminder, stop) {
                config
                    .thresholds
                    .insert(kind, DetectorThreshold::new(reminder as u32, stop as u32));
            }
        }
    }
    Some(config)
}

/// settings 的检测器名（camelCase）→ 枚举。未知名字忽略。
fn loop_detector_kind_from_str(name: &str) -> Option<LoopDetectorKind> {
    use LoopDetectorKind::*;
    Some(match name {
        "consecutiveToolCalls" => ConsecutiveToolCalls,
        "globalRepeatedToolCalls" => GlobalRepeatedToolCalls,
        "alternatingToolCalls" => AlternatingToolCalls,
        "readFileLoop" => ReadFileLoop,
        "shellStagnation" => ShellStagnation,
        "actionStagnation" => ActionStagnation,
        "invalidArgumentRepeat" => InvalidArgumentRepeat,
        "executionFailureRepeat" => ExecutionFailureRepeat,
        "repeatedThought" => RepeatedThought,
        "contentChanting" => ContentChanting,
        "longCycleRepetition" => LongCycleRepetition,
        "turnToolCallLimit" => TurnToolCallLimit,
        _ => return None,
    })
}
