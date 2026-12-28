//! 设置对象的深度合并，保留合并后的原始 JSON 与键序。

use indexmap::IndexMap;
use serde_json::Value;

use super::schema::{
    AccessibilitySettingsInput, BranchSummarySettings, CodemodeSettings, CompactionModelOverride,
    CompactionSettings, CredentialsSettings, DiffSettingsInput, HttpSettings, ImageSettings,
    MarkdownSettings, ModelThinkingLevel, NotificationsSettings, PasteSettingsInput,
    ProviderRetrySettings, RetrySettings, Settings, StatusLineSettingsInput, TerminalSettings,
    TerminalTitleSettingsInput, ThinkingBudgetsSettings, UiSettings, WarningSettings,
    WorkbenchSettingsInput,
};
use super::tools;

/// `deepMergeObjects` 的「可合并对象」判定：`typeof === "object" && !== null && !Array`。
fn is_mergeable_object(value: &Value) -> bool {
    value.is_object()
}

/// 两个普通 JSON 对象的递归合并：base 键序在前，override 新增键按遍历序追加，
/// 两边都是对象时递归，否则整体替换（数组也整体替换）。
fn merge_value_objects(
    base: &serde_json::Map<String, Value>,
    overrides: &serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
    let mut result = base.clone();
    for (key, override_value) in overrides {
        let merged = match (result.get(key), override_value) {
            (Some(base_value), override_value)
                if is_mergeable_object(base_value) && is_mergeable_object(override_value) =>
            {
                match (base_value, override_value) {
                    (Value::Object(base_object), Value::Object(override_object)) => {
                        Value::Object(merge_value_objects(base_object, override_object))
                    }
                    _ => override_value.clone(),
                }
            }
            _ => override_value.clone(),
        };
        result.insert(key.clone(), merged);
    }
    result
}

/// 设置对象的深度合并（每个参与嵌套合并的 `settings_object!` 结构体实现一次；
/// 输入/迁移用的 `SettingsInput`、`RetrySettingsInput`、`SkillsSettings` 与枚举载荷
/// `PackageSourceObject` 不实现）。
trait SettingsMerge: Clone {
    fn merge(base: &Self, over: &Self) -> Self;
}

/// 合并两侧的 `extra`：只处理**未知键**；已知键（含类型不符的原值）由字段分支完整处理。
/// 未知键按普通对象递归合并，其余情况 override 直接覆盖。
fn merge_extra_values(
    target: &mut IndexMap<String, Value>,
    overrides: &IndexMap<String, Value>,
    known_keys: &[&str],
) {
    for (key, value) in overrides {
        if known_keys.contains(&key.as_str()) {
            continue;
        }
        let merged = match (target.get(key), value) {
            (Some(Value::Object(base_object)), Value::Object(override_object)) => {
                Value::Object(merge_value_objects(base_object, override_object))
            }
            _ => value.clone(),
        };
        target.insert(key.clone(), merged);
    }
}

/// `deepMergeObjects` 对单个字段值的语义：双方都是可合并对象时逐键递归，否则 override 覆盖。
pub(super) fn merge_json_value(base: Option<&Value>, overrides: &Value) -> Value {
    match (base, overrides) {
        (Some(Value::Object(base_object)), Value::Object(override_object)) => {
            Value::Object(merge_value_objects(base_object, override_object))
        }
        _ => overrides.clone(),
    }
}

/// 把合并后的原始 JSON 解析成类型化容器；失败时把原值放进 `extra`（getter 会回落读它）。
pub(super) fn deserialize_merged<T: serde::de::DeserializeOwned>(
    merged: Value,
    key: &str,
    extra: &mut IndexMap<String, Value>,
) -> Option<T> {
    match serde_json::from_value::<T>(merged.clone()) {
        Ok(value) => Some(value),
        Err(_) => {
            extra.insert(key.to_string(), merged);
            None
        }
    }
}

// 合并宏按字段种类分派（`$kind` 由下面的 `impl_settings_merge!` 调用点给出）：
//
// - `(scalar)`：override 有类型化值则整体替换；没有时若 override 的 `extra` 保留了该键，
//   说明它在 override 层是 `null` 或类型不符，必须用原始值覆盖 base，并把 base 的类型化
//   值清成 `None`。
// - `(object T)` / `(record T)` / `(map T)`：尽量递归合并类型化值；只要一侧无法整体解析，
//   就退回原始 JSON 逐键合并再尝试反序列化，让合法条目不被另一侧的非法值吞掉。
// - `(raw_object)`：直接递归合并 JSON，保留非法值供 getter 诊断。
//
// 每个分支都同步维护 `extra`：类型化成功则删除同名原始值，失败则把合并后的原始 JSON
// 放回 `extra`。因此 `Settings::raw(key)`（类型化优先、其次 extra）始终返回合并后的当前
// 值，getter 的原始值回落才不会读到 base 的旧值。
macro_rules! impl_settings_merge {
    (
        $name:ident {
            $(
                $field:ident : $key:literal : $kind:tt
            ),* $(,)?
        }
    ) => {
        impl SettingsMerge for $name {
            fn merge(base: &Self, over: &Self) -> Self {
                let mut result = base.clone();
                $(
                    impl_settings_merge!(@field result, base, over, $field, $key, $kind);
                )*
                merge_extra_values(&mut result.extra, &over.extra, $name::known_keys());
                result
            }
        }
    };

    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (scalar)) => {
        if let Some(value) = &$over.$field {
            $result.$field = Some(value.clone());
            $result.extra.shift_remove($key);
        } else if let Some(raw) = $over.extra.get($key) {
            // `null` / 类型不符的原始值整体覆盖（getter 读 `extra` 时按 JS 语义回落）。
            $result.$field = None;
            $result.extra.insert($key.to_string(), raw.clone());
        }
    };

    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (raw_object)) => {
        if let Some(value) = $over.$field.as_ref().or_else(|| $over.extra.get($key)) {
            let base = $base.$field.as_ref().or_else(|| $base.extra.get($key));
            $result.$field = Some(merge_json_value(base, value));
            $result.extra.shift_remove($key);
        }
    };

    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (typed_json_object)) => {
        if let Some(over) = $over.raw($key) {
            let base = $base.raw($key);
            let merged = merge_json_value(base.as_ref(), &over);
            $result.$field = deserialize_merged(merged, $key, &mut $result.extra);
            if $result.$field.is_some() {
                $result.extra.shift_remove($key);
            }
        }
    };

    // 嵌套对象：两侧都能整体解析时逐字段合并；任一侧无法整体解析时退回原始 JSON 逐键
    // 合并（TS `deepMergeObjects` 只让真正非法的条目失去类型化表示，合法条目必须保留）。
    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (object $ty:ty)) => {
        match (&$over.$field, &$base.$field) {
            (Some(over_value), Some(base_value)) => {
                $result.$field = Some(<$ty as SettingsMerge>::merge(base_value, over_value));
                $result.extra.shift_remove($key);
            }
            (Some(over_value), None) => {
                if let Some(base_raw) = $base.extra.get($key) {
                    let over_raw = serde_json::to_value(over_value).unwrap_or(Value::Null);
                    let merged = merge_json_value(Some(base_raw), &over_raw);
                    $result.$field =
                        deserialize_merged::<$ty>(merged, $key, &mut $result.extra);
                    if $result.$field.is_some() {
                        $result.extra.shift_remove($key);
                    }
                } else {
                    $result.$field = Some(over_value.clone());
                    $result.extra.shift_remove($key);
                }
            }
            (None, _) => {
                if let Some(over_raw) = $over.extra.get($key) {
                    let base_raw = $base.raw($key);
                    let merged = merge_json_value(base_raw.as_ref(), over_raw);
                    $result.$field =
                        deserialize_merged::<$ty>(merged, $key, &mut $result.extra);
                    if $result.$field.is_some() {
                        $result.extra.shift_remove($key);
                    }
                }
            }
        }
    };

    // record（`IndexMap<String, 嵌套对象>`）：两侧都能整体解析时逐条目合并类型化值；
    // 任一侧整张 record 无法解析时退回原始 JSON 逐键合并，保留另一层的合法条目。
    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (record $ty:ty)) => {
        if let Some(over_map) = &$over.$field {
            if $base.$field.is_none() && $base.extra.contains_key($key) {
                let base_raw = $base.raw($key).unwrap_or(Value::Null);
                let over_raw = serde_json::to_value(over_map).unwrap_or(Value::Null);
                let merged = merge_json_value(Some(&base_raw), &over_raw);
                $result.$field =
                    deserialize_merged::<IndexMap<String, $ty>>(merged, $key, &mut $result.extra);
                if $result.$field.is_some() {
                    $result.extra.shift_remove($key);
                }
            } else {
                let mut merged = $base.$field.clone().unwrap_or_default();
                for (entry_key, value) in over_map {
                    let merged_value = match merged.get(entry_key) {
                        Some(base_value) => <$ty as SettingsMerge>::merge(base_value, value),
                        None => value.clone(),
                    };
                    merged.insert(entry_key.clone(), merged_value);
                }
                $result.$field = Some(merged);
                $result.extra.shift_remove($key);
            }
        } else if let Some(over_raw) = $over.extra.get($key) {
            let base_raw = $base.raw($key);
            let merged = merge_json_value(base_raw.as_ref(), over_raw);
            $result.$field =
                deserialize_merged::<IndexMap<String, $ty>>(merged, $key, &mut $result.extra);
            if $result.$field.is_some() {
                $result.extra.shift_remove($key);
            }
        }
    };

    // map（`IndexMap<String, 标量>`，如 modelThinkingLevels）：语义与 record 相同。
    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (map $ty:ty)) => {
        if let Some(over_map) = &$over.$field {
            if $base.$field.is_none() && $base.extra.contains_key($key) {
                let base_raw = $base.raw($key).unwrap_or(Value::Null);
                let over_raw = serde_json::to_value(over_map).unwrap_or(Value::Null);
                let merged = merge_json_value(Some(&base_raw), &over_raw);
                $result.$field =
                    deserialize_merged::<IndexMap<String, $ty>>(merged, $key, &mut $result.extra);
                if $result.$field.is_some() {
                    $result.extra.shift_remove($key);
                }
            } else {
                let mut merged = $base.$field.clone().unwrap_or_default();
                for (entry_key, value) in over_map {
                    merged.insert(entry_key.clone(), value.clone());
                }
                $result.$field = Some(merged);
                $result.extra.shift_remove($key);
            }
        } else if let Some(over_raw) = $over.extra.get($key) {
            let base_raw = $base.raw($key);
            let merged = merge_json_value(base_raw.as_ref(), over_raw);
            $result.$field =
                deserialize_merged::<IndexMap<String, $ty>>(merged, $key, &mut $result.extra);
            if $result.$field.is_some() {
                $result.extra.shift_remove($key);
            }
        }
    };
}

impl_settings_merge!(CompactionModelOverride {
    reserve_tokens: "reserveTokens": (scalar),
    keep_recent_tokens: "keepRecentTokens": (scalar),
});

impl_settings_merge!(CompactionSettings {
    enabled: "enabled": (scalar),
    trigger: "trigger": (scalar),
    reserve_tokens: "reserveTokens": (scalar),
    keep_recent_tokens: "keepRecentTokens": (scalar),
    model_overrides: "modelOverrides": (record CompactionModelOverride),
});

impl_settings_merge!(BranchSummarySettings {
    reserve_tokens: "reserveTokens": (scalar),
    skip_prompt: "skipPrompt": (scalar),
});

impl_settings_merge!(ProviderRetrySettings {
    timeout_ms: "timeoutMs": (scalar),
    max_retries: "maxRetries": (scalar),
    max_retry_delay_ms: "maxRetryDelayMs": (scalar),
});

impl_settings_merge!(RetrySettings {
    enabled: "enabled": (scalar),
    max_retries: "maxRetries": (scalar),
    base_delay_ms: "baseDelayMs": (scalar),
    max_agent_delay_ms: "maxAgentDelayMs": (scalar),
    provider: "provider": (object ProviderRetrySettings),
});

impl_settings_merge!(TerminalSettings {
    show_images: "showImages": (scalar),
    image_width_cells: "imageWidthCells": (scalar),
    clear_on_shrink: "clearOnShrink": (scalar),
    show_terminal_progress: "showTerminalProgress": (scalar),
    hyperlinks: "hyperlinks": (scalar),
    images: "images": (scalar),
    true_color: "trueColor": (scalar),
});

impl_settings_merge!(ImageSettings {
    auto_resize: "autoResize": (scalar),
    block_images: "blockImages": (scalar),
});

impl_settings_merge!(UiSettings {
    locale: "locale": (scalar),
    output_language: "outputLanguage": (scalar),
    paste: "paste": (object PasteSettingsInput),
    thinking: "thinking": (scalar),
    exit_transcript: "exit_transcript": (scalar),
    tools: "tools": (scalar),
    notify: "notify": (scalar),
    notify_command: "notifyCommand": (scalar),
    mouse: "mouse": (scalar),
    resume_interrupted: "resumeInterrupted": (scalar),
});

impl_settings_merge!(NotificationsSettings {
    enabled: "enabled": (scalar),
    osc9: "osc9": (scalar),
});

impl_settings_merge!(WorkbenchSettingsInput {
    enabled: "enabled": (scalar),
    readonly: "readonly": (scalar),
});

impl_settings_merge!(PasteSettingsInput {
    enabled: "enabled": (scalar),
    max_lines: "maxLines": (scalar),
    max_chars: "maxChars": (scalar),
    bracketed: "bracketed": (scalar),
    burst_ms: "burstMs": (scalar),
});

impl_settings_merge!(DiffSettingsInput {
    syntax_highlight: "syntaxHighlight": (scalar),
    word_level: "wordLevel": (scalar),
    context_lines: "contextLines": (scalar),
    show_line_numbers: "showLineNumbers": (scalar),
});

impl_settings_merge!(StatusLineSettingsInput {
    kind: "type": (scalar),
    items: "items": (scalar),
    command: "command": (scalar),
    timeout_ms: "timeoutMs": (scalar),
    refresh_interval_ms: "refreshIntervalMs": (scalar),
    include_ops: "includeOps": (scalar),
});

impl_settings_merge!(TerminalTitleSettingsInput {
    enabled: "enabled": (scalar),
    template: "template": (scalar),
});

impl_settings_merge!(AccessibilitySettingsInput {
    linear_mode: "linearMode": (scalar),
});

impl_settings_merge!(ThinkingBudgetsSettings {
    minimal: "minimal": (scalar),
    low: "low": (scalar),
    medium: "medium": (scalar),
    high: "high": (scalar),
    xhigh: "xhigh": (scalar),
    max: "max": (scalar),
});

impl_settings_merge!(MarkdownSettings {
    code_block_indent: "codeBlockIndent": (scalar),
    mermaid: "mermaid": (scalar),
});

impl_settings_merge!(WarningSettings {
    anthropic_extra_usage: "anthropicExtraUsage": (scalar),
});

impl_settings_merge!(CodemodeSettings {
    mode: "mode": (scalar),
    inline_budget: "inlineBudget": (scalar),
});

impl_settings_merge!(CredentialsSettings {
    store: "store": (scalar),
});

impl_settings_merge!(HttpSettings {
    ca_file: "caFile": (scalar),
    client_cert: "clientCert": (scalar),
    client_key: "clientKey": (scalar),
    client_key_passphrase: "clientKeyPassphrase": (scalar),
});

impl_settings_merge!(Settings {
    schema: "$schema": (scalar),
    last_changelog_version: "lastChangelogVersion": (scalar),
    default_provider: "defaultProvider": (scalar),
    default_model: "defaultModel": (scalar),
    default_thinking_level: "defaultThinkingLevel": (scalar),
    model_thinking_levels: "modelThinkingLevels": (map ModelThinkingLevel),
    transport: "transport": (scalar),
    session_share_destination: "sessionShareDestination": (scalar),
    steering_mode: "steeringMode": (scalar),
    follow_up_mode: "followUpMode": (scalar),
    theme: "theme": (scalar),
    compaction: "compaction": (object CompactionSettings),
    branch_summary: "branchSummary": (object BranchSummarySettings),
    retry: "retry": (object RetrySettings),
    hide_thinking_block: "hideThinkingBlock": (scalar),
    show_cache_miss_notices: "showCacheMissNotices": (scalar),
    external_editor: "externalEditor": (scalar),
    shell_path: "shellPath": (scalar),
    quiet_startup: "quietStartup": (scalar),
    default_project_trust: "defaultProjectTrust": (scalar),
    shell_command_prefix: "shellCommandPrefix": (scalar),
    npm_command: "npmCommand": (scalar),
    collapse_changelog: "collapseChangelog": (scalar),
    enable_install_telemetry: "enableInstallTelemetry": (scalar),
    enable_analytics: "enableAnalytics": (scalar),
    tracking_id: "trackingId": (scalar),
    packages: "packages": (scalar),
    extensions: "extensions": (scalar),
    device_id: "deviceId": (scalar),
    skills: "skills": (scalar),
    prompts: "prompts": (scalar),
    themes: "themes": (scalar),
    enable_skill_commands: "enableSkillCommands": (scalar),
    terminal: "terminal": (object TerminalSettings),
    images: "images": (object ImageSettings),
    ui: "ui": (object UiSettings),
    output_language: "output_language": (scalar),
    notifications: "notifications": (object NotificationsSettings),
    workbench: "workbench": (object WorkbenchSettingsInput),
    diff: "diff": (object DiffSettingsInput),
    status_line: "statusLine": (object StatusLineSettingsInput),
    terminal_title: "terminalTitle": (object TerminalTitleSettingsInput),
    accessibility: "accessibility": (object AccessibilitySettingsInput),
    enabled_models: "enabledModels": (scalar),
    default_tools: "defaultTools": (scalar),
    double_escape_action: "doubleEscapeAction": (scalar),
    tree_filter_mode: "treeFilterMode": (scalar),
    thinking_budgets: "thinkingBudgets": (object ThinkingBudgetsSettings),
    editor_padding_x: "editorPaddingX": (scalar),
    output_pad: "outputPad": (scalar),
    autocomplete_max_visible: "autocompleteMaxVisible": (scalar),
    show_hardware_cursor: "showHardwareCursor": (scalar),
    markdown: "markdown": (object MarkdownSettings),
    warnings: "warnings": (object WarningSettings),
    codemode: "codemode": (object CodemodeSettings),
    session_dir: "sessionDir": (scalar),
    http_proxy: "httpProxy": (scalar),
    http_idle_timeout_ms: "httpIdleTimeoutMs": (scalar),
    http: "http": (object HttpSettings),
    credentials: "credentials": (object CredentialsSettings),
    cache_warming: "cacheWarming": (scalar),
    cache_retention: "cacheRetention": (scalar),
    websocket_connect_timeout_ms: "websocketConnectTimeoutMs": (scalar),
    tui_mode: "tuiMode": (scalar),
    fullscreen_exit_output: "fullscreenExitOutput": (scalar),
    fullscreen_scrollbar: "fullscreenScrollbar": (scalar),
    fullscreen_copy_on_select: "fullscreenCopyOnSelect": (scalar),
    fullscreen_wheel_scroll_lines: "fullscreenWheelScrollLines": (scalar),
    shell: "shell": (raw_object),
    background: "background": (raw_object),
    work_engagement: "workEngagement": (raw_object),
    work: "work": (raw_object),
    disable_all_hooks: "disableAllHooks": (scalar),
    hooks_require_approval: "hooksRequireApproval": (scalar),
    hook_trust: "hookTrust": (scalar),
    sandbox: "sandbox": (scalar),
    memory: "memory": (typed_json_object),
    fallback_disabled: "fallbackDisabled": (scalar),
    fallback_models: "fallbackModels": (scalar),
    fast_model: "fastModel": (scalar),
    fast_mode: "fastMode": (scalar),
    fast_mode_per_session_opt_in: "fastModePerSessionOptIn": (scalar),
    text_verbosity: "textVerbosity": (scalar),
    always_thinking_enabled: "alwaysThinkingEnabled": (scalar),
    tools: "tools": (typed_json_object),
    web: "web": (typed_json_object),
    ide: "ide": (typed_json_object),
    git: "git": (typed_json_object),
    review: "review": (typed_json_object),
    session_retention: "sessionRetention": (typed_json_object),
    pm: "pm": (typed_json_object),
    backup: "backup": (typed_json_object),
    telemetry: "telemetry": (typed_json_object),
    updates: "updates": (typed_json_object),
});

/// `deepMergeSettings(base, overrides)`：project/overrides 优先，嵌套对象递归合并。
///
/// 合并语义：只有两侧都是 JSON 对象时才递归，数组、标量与 `null` 都整体替换。类型化字段
/// 的序列化顺序由 schema 结构体的声明顺序决定；`extra` 里的未知键保持 base 的插入顺序，
/// override 的新增键按遍历顺序追加。
///
/// `defaultTools` 不走上面的普通合并：它先取自 `raw("defaultTools")` 的原始值，交给
/// `tools::merge_default_tools_raw` 处理——纯 `+name` / `-name` 修饰符列表会追加到继承
/// 列表，其它值（含非法值）整体替换；合并结果能解析成 `Vec<String>` 才写回类型化字段，
/// 否则放进 `extra`。原因是 settings 文件内容未经校验，`defaultTools` 可能是无法解析成
/// `Vec<String>` 的任意 JSON（混合数组、字符串等，见 `tools::merge_default_tools_raw` 的
/// 文档说明）；这类值只存在于 `extra`，因此统一从 `raw("defaultTools")` 按 TS 的
/// `Array.isArray` / 全修饰符规则处理。
#[deprecated(note = "use ConfigLayers::resolve for effective settings")]
pub fn deep_merge_settings(base: &Settings, overrides: &Settings) -> Settings {
    let mut merged = SettingsMerge::merge(base, overrides);
    let base_tools = base.raw("defaultTools");
    let override_tools = overrides.raw("defaultTools");
    if let Some(default_tools) =
        tools::merge_default_tools_raw(base_tools.as_ref(), override_tools.as_ref())
    {
        match serde_json::from_value::<Vec<String>>(default_tools.clone()) {
            Ok(list) => {
                merged.default_tools = Some(list);
                merged.extra.shift_remove("defaultTools");
            }
            Err(_) => {
                merged.default_tools = None;
                merged
                    .extra
                    .insert("defaultTools".to_string(), default_tools);
            }
        }
    }
    merged
}
