//! WP06-S2 的 AC06、AC07、AC08 配置解析测试，不启动进程、不建立套接字。

use std::time::Duration;

use kiana_hooks::{
    CommandHookConfig, DEFAULT_PROMPT_TIMEOUT, HookConfigLoad, HookEvent, HookHandlerConfig,
    HookRegistry, HookSource, HooksConfig, IfCondition, IfConditionError, PromptHookConfig,
    event_supports_if,
};
use serde_json::{Map, Value, json};

fn pre_tool_use(handler: Value) -> Value {
    json!({"PreToolUse": [{"hooks": [handler]}]})
}

fn first_command(load: &HookConfigLoad) -> &CommandHookConfig {
    let HookHandlerConfig::Command(command) =
        &load.config.event_groups(HookEvent::PreToolUse)[0].hooks[0]
    else {
        panic!("expected a command handler");
    };
    command
}

fn first_prompt(load: &HookConfigLoad) -> &PromptHookConfig {
    let HookHandlerConfig::Prompt(prompt) =
        &load.config.event_groups(HookEvent::PreToolUse)[0].hooks[0]
    else {
        panic!("expected a prompt handler");
    };
    prompt
}

#[test]
fn valid_if_compiles() {
    let load = HooksConfig::from_value(&pre_tool_use(json!({
        "command": "guard.sh", "if": "Bash(git commit:*)"
    })));
    assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
    let condition = first_command(&load)
        .if_condition
        .as_ref()
        .expect("if 已编译");
    assert_eq!(condition.tool_name(), "bash");
    assert_eq!(condition.content(), Some("git commit:*"));
    assert!(condition.matches("bash", &json!({"command": "git commit -m x"})));
    assert!(condition.matches("Bash", &json!({"command": "git commit"})));
    assert!(!condition.matches("bash", &json!({"command": "git commitx"})));
    assert!(!condition.matches("bash", &json!({"command": "git status"})));
    assert!(!condition.matches("read", &json!({"file_path": "a.txt"})));
}

#[test]
fn invalid_if_is_disabled_with_diagnostic() {
    let load = HooksConfig::from_value(&json!({
        "PreToolUse": [{"hooks": [
            {"command": "bad.sh", "if": "Bash(git commit"},
            {"command": "good.sh", "if": "Bash(git status:*)"}
        ]}]
    }));
    assert_eq!(load.diagnostics.len(), 1, "{:?}", load.diagnostics);
    assert_eq!(load.diagnostics[0].code, "hook_config_invalid_if");
    assert_eq!(load.diagnostics[0].path, "hooks.PreToolUse.0.hooks.0.if");
    assert_eq!(load.diagnostics[0].event, Some(HookEvent::PreToolUse));
    let groups = load.config.event_groups(HookEvent::PreToolUse);
    assert_eq!(groups[0].hooks.len(), 1);
    assert_eq!(first_command(&load).command, "good.sh");

    let mut registry = HookRegistry::new();
    let diagnostics = registry.add_source(HookSource::User, load, true);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(registry.len(), 1, "被禁用的 hook 不进入 registry");
}

#[test]
fn unsupported_if_content_reports_diagnostic_at_the_field() {
    let hooks = json!({"PreToolUse": [{"hooks": [
        {"command": "guard.sh", "if": "mcp__srv__tool(foo)"},
        {"type": "prompt", "prompt": "check", "if": "Grep(foo)"},
        {"command": "guard.sh", "if": "mcp__srv__tool(*)"}
    ]}]});
    let load = HooksConfig::from_value(&hooks);
    assert_eq!(load.diagnostics.len(), 2);
    for (index, tool) in ["mcp__srv__tool", "grep"].into_iter().enumerate() {
        let diagnostic = &load.diagnostics[index];
        assert_eq!(diagnostic.code, "hook_if_content_unsupported");
        assert_eq!(diagnostic.event, Some(HookEvent::PreToolUse));
        assert_eq!(
            diagnostic.path,
            format!("hooks.PreToolUse.0.hooks.{index}.if")
        );
        assert!(diagnostic.message.contains(tool));
    }
    assert_eq!(
        load.config.event_groups(HookEvent::PreToolUse)[0]
            .hooks
            .len(),
        1
    );
    assert_eq!(
        first_command(&load)
            .if_condition
            .as_ref()
            .unwrap()
            .content(),
        None
    );
    let strict = HooksConfig::from_value_strict(&hooks).unwrap_err();
    assert_eq!(strict.code, load.diagnostics[0].code);
    assert_eq!(strict.path, load.diagnostics[0].path);
}

#[test]
fn if_on_unsupported_event_is_diagnostic() {
    assert!(!event_supports_if(HookEvent::SessionStart));
    let load = HooksConfig::from_value(&json!({
        "SessionStart": [{"hooks": [{"command": "setup.sh", "if": "Bash(git status)"}]}]
    }));
    assert_eq!(load.diagnostics.len(), 1, "{:?}", load.diagnostics);
    assert_eq!(load.diagnostics[0].code, "hook_config_invalid_if");
    assert_eq!(load.diagnostics[0].path, "hooks.SessionStart.0.hooks.0.if");
    assert!(load.config.event_groups(HookEvent::SessionStart).is_empty());
    let mut registry = HookRegistry::new();
    registry.add_source(HookSource::User, load, true);
    assert_eq!(registry.len(), 0);
}

#[test]
fn once_status_message_async_rewake_parse() {
    let load = HooksConfig::from_value(&pre_tool_use(json!({
        "command": "lint.sh", "once": true, "asyncRewake": true, "statusMessage": "linting"
    })));
    assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
    let command = first_command(&load);
    assert!(command.once);
    assert!(command.async_rewake);
    assert!(command.is_async, "asyncRewake 隐含 async");
    assert_eq!(command.status_message.as_deref(), Some("linting"));

    let load = HooksConfig::from_value(&pre_tool_use(json!({"command": "plain.sh"})));
    let command = first_command(&load);
    assert!(!command.once);
    assert!(!command.async_rewake);
    assert!(!command.is_async);
    assert!(command.status_message.is_none());
    assert!(command.if_condition.is_none());
}

#[test]
fn wrong_types_are_typed_errors_with_field_path() {
    for (field, value) in [
        ("once", json!("yes")),
        ("asyncRewake", json!(1)),
        ("statusMessage", json!(42)),
    ] {
        let mut handler = Map::new();
        handler.insert("command".into(), json!("guard.sh"));
        handler.insert(field.into(), value);
        let hooks = pre_tool_use(Value::Object(handler));
        let path = format!("hooks.PreToolUse.0.hooks.0.{field}");
        let error = HooksConfig::from_value_strict(&hooks).expect_err("expected a field error");
        assert_eq!(error.code, "hook_config_invalid_type");
        assert_eq!(error.path, path);
        assert!(error.to_string().contains(&path));

        let load = HooksConfig::from_value(&hooks);
        assert_eq!(load.diagnostics.len(), 1, "{:?}", load.diagnostics);
        assert_eq!(load.diagnostics[0].code, error.code);
        assert_eq!(load.diagnostics[0].path, error.path);
        assert!(load.config.event_groups(HookEvent::PreToolUse).is_empty());
    }
}

#[test]
fn prompt_handler_requires_prompt() {
    let load = HooksConfig::from_value(&pre_tool_use(json!({
        "type": "prompt", "prompt": "check $ARGUMENTS"
    })));
    assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
    let prompt = first_prompt(&load);
    assert_eq!(prompt.prompt, "check $ARGUMENTS");
    assert_eq!(prompt.timeout, DEFAULT_PROMPT_TIMEOUT);
    assert_eq!(DEFAULT_PROMPT_TIMEOUT, Duration::from_secs(30));
    assert!(prompt.model.is_none());
    assert!(prompt.status_message.is_none());
    assert!(prompt.if_condition.is_none());
    assert!(!prompt.once);

    for handler in [
        json!({"type": "prompt"}),
        json!({"type": "prompt", "prompt": ""}),
        json!({"type": "prompt", "prompt": "   "}),
        json!({"type": "prompt", "prompt": 42}),
    ] {
        let hooks = pre_tool_use(handler);
        let error = HooksConfig::from_value_strict(&hooks).expect_err("expected a prompt error");
        assert_eq!(error.code, "hook_config_invalid_prompt");
        assert_eq!(error.path, "hooks.PreToolUse.0.hooks.0.prompt");

        let load = HooksConfig::from_value(&hooks);
        assert_eq!(load.diagnostics.len(), 1, "{:?}", load.diagnostics);
        assert_eq!(load.diagnostics[0].code, error.code);
        assert_eq!(load.diagnostics[0].path, error.path);
        assert!(load.config.event_groups(HookEvent::PreToolUse).is_empty());
    }
}

#[test]
fn prompt_handler_timeout_bounds() {
    for timeout in [json!(0), json!(-1), json!(3601), json!(1e100), json!("30")] {
        let hooks = pre_tool_use(json!({"type": "prompt", "prompt": "check", "timeout": timeout}));
        let error = HooksConfig::from_value_strict(&hooks).expect_err("expected a timeout error");
        assert_eq!(error.code, "hook_config_invalid_timeout");
        assert_eq!(error.path, "hooks.PreToolUse.0.hooks.0.timeout");
    }

    for (timeout, expected) in [
        (json!(60), Duration::from_secs(60)),
        (json!(0.5), Duration::from_millis(500)),
    ] {
        let hooks = pre_tool_use(json!({"type": "prompt", "prompt": "check", "timeout": timeout}));
        let load = HooksConfig::from_value(&hooks);
        assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
        assert_eq!(first_prompt(&load).timeout, expected);
    }
}

#[test]
fn prompt_handler_model_optional() {
    let load = HooksConfig::from_value(&pre_tool_use(json!({"type": "prompt", "prompt": "check"})));
    assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
    assert!(first_prompt(&load).model.is_none());

    let load = HooksConfig::from_value(&pre_tool_use(json!({
        "type": "prompt", "prompt": "check", "model": "small"
    })));
    assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
    assert_eq!(first_prompt(&load).model.as_deref(), Some("small"));

    let hooks = pre_tool_use(json!({"type": "prompt", "prompt": "check", "model": 3}));
    let error = HooksConfig::from_value_strict(&hooks).expect_err("expected a model type error");
    assert_eq!(error.code, "hook_config_invalid_type");
    assert_eq!(error.path, "hooks.PreToolUse.0.hooks.0.model");
}

#[test]
fn http_if_is_ignored() {
    let load = HooksConfig::from_value(&pre_tool_use(json!({
        "type": "http", "url": "http://127.0.0.1:8080/hook",
        "if": "Bash(git commit:*)", "once": true, "statusMessage": "checking"
    })));
    assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
    assert!(matches!(
        &load.config.event_groups(HookEvent::PreToolUse)[0].hooks[0],
        HookHandlerConfig::Http(_)
    ));
}

#[test]
fn strict_and_lenient_agree_on_valid_config() {
    let hooks = json!({
        "PreToolUse": [{"hooks": [
            {"command": "guard.sh", "if": "Bash(git commit:*)", "once": true, "statusMessage": "checking"},
            {"type": "prompt", "prompt": "check", "model": "small", "timeout": 10}
        ]}],
        "PostToolUse": [{"hooks": [{"type": "http", "url": "http://127.0.0.1:8080/hook"}]}]
    });
    let strict = HooksConfig::from_value_strict(&hooks).expect("expected a valid config");
    let load = HooksConfig::from_value(&hooks);
    assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
    assert!(strict.event_counts().eq(load.config.event_counts()));
    assert_eq!(strict.event_groups(HookEvent::PreToolUse)[0].hooks.len(), 2);
    let groups = load.config.event_groups(HookEvent::PreToolUse);
    assert_eq!(groups[0].hooks.len(), 2);
}

#[test]
fn if_condition_parsing_table() {
    for (input, tool, content) in [
        ("Bash", "bash", None),
        ("bash(git status)", "bash", Some("git status")),
        ("Bash(git commit:*)", "bash", Some("git commit:*")),
        ("Bash(git *)", "bash", Some("git *")),
        (
            r"Bash(git log --format=\(test\))",
            "bash",
            Some("git log --format=(test)"),
        ),
        ("Glob(src/**)", "find", Some("src/**")),
        ("ApplyPatch", "apply_patch", None),
        ("mcp__github__search", "mcp__github__search", None),
    ] {
        let condition = IfCondition::parse(input).expect("expected a valid condition");
        assert_eq!(condition.tool_name(), tool, "{input:?}");
        assert_eq!(condition.content(), content, "{input:?}");
    }

    let wildcard = IfCondition::parse("Bash(git *)").unwrap();
    assert!(wildcard.matches("bash", &json!({"command": "git status"})));
    assert!(!wildcard.matches("bash", &json!({"command": "npm install"})));

    let escaped = IfCondition::parse(r"Bash(git log --format=\(test\))").unwrap();
    assert!(escaped.matches("bash", &json!({"command": "git log --format=(test)"})));

    assert_eq!(
        IfCondition::parse("NotATool(x)"),
        Err(IfConditionError::UnknownTool("NotATool".into()))
    );
    for input in ["Bash(", "Bash(git commit", "Bash(git commit)x", "Bash)x("] {
        assert_eq!(
            IfCondition::parse(input),
            Err(IfConditionError::UnbalancedParens(input.into()))
        );
    }
    assert_eq!(
        IfCondition::parse("(x)"),
        Err(IfConditionError::MissingToolName("(x)".into()))
    );
    for input in ["", "   "] {
        assert_eq!(IfCondition::parse(input), Err(IfConditionError::Empty));
    }
}
