//! WP06-S2 的 AC06、AC07、AC08 配置解析测试，不启动进程、不建立套接字。

use std::time::Duration;

use kiana_policy::hooks::{
    CommandHookConfig, DEFAULT_PROMPT_TIMEOUT, HookConfigLoad, HookEnforcement, HookEvent,
    HookFailurePolicy, HookHandlerConfig, HookRegistry, HookSource, HooksConfig, IfCondition,
    IfConditionError, PromptHookConfig, event_supports_if,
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
fn http_common_fields_are_validated_and_exposed() {
    let load = HooksConfig::from_value(&pre_tool_use(json!({
        "type": "http", "url": "http://127.0.0.1:8080/hook",
        "if": "Bash(echo:*)", "once": true, "statusMessage": "checking"
    })));
    assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
    let handler = &load.config.event_groups(HookEvent::PreToolUse)[0].hooks[0];
    let HookHandlerConfig::Http(http) = handler else {
        panic!("expected an HTTP handler");
    };
    assert_eq!(handler.if_condition(), http.if_condition.as_ref());
    assert!(
        handler
            .if_condition()
            .unwrap()
            .matches("bash", &json!({"command": "echo hi"}))
    );
    assert!(handler.once());
    assert_eq!(handler.status_message(), Some("checking"));

    for (field, value) in [
        ("if", json!("Bash(")),
        ("if", Value::Null),
        ("once", json!("yes")),
        ("once", Value::Null),
        ("statusMessage", json!(42)),
        ("statusMessage", Value::Null),
    ] {
        let mut handler = json!({"type": "http", "url": "https://example.test/hook"});
        handler[field] = value;
        let config = pre_tool_use(handler);
        let error = HooksConfig::from_value_strict(&config).unwrap_err();
        assert_eq!(error.path, format!("hooks.PreToolUse.0.hooks.0.{field}"));
        let load = HooksConfig::from_value(&config);
        assert!(load.is_empty());
        assert_eq!(load.diagnostics[0].path, error.path);
    }

    let error = HooksConfig::from_value_strict(&json!({
        "SessionStart": [{"hooks": [
            {"type": "http", "url": "https://example.test/hook", "if": "Bash"}
        ]}]
    }))
    .unwrap_err();
    assert_eq!(error.code, "hook_config_invalid_if");
    assert_eq!(error.path, "hooks.SessionStart.0.hooks.0.if");
}

#[test]
fn http_async_fields_are_rejected_even_when_explicitly_disabled() {
    for field in ["async", "asyncRewake"] {
        for value in [json!(true), json!(false), Value::Null, json!("yes")] {
            let mut handler = json!({"type": "http", "url": "https://example.test/hook"});
            handler[field] = value;
            let config = pre_tool_use(handler);
            let error = HooksConfig::from_value_strict(&config).unwrap_err();
            assert_eq!(error.code, "hook_config_unsupported_field");
            assert_eq!(error.path, format!("hooks.PreToolUse.0.hooks.0.{field}"));
            assert!(error.message.contains(&format!("Remove `{field}`")));

            let load = HooksConfig::from_value(&config);
            assert!(load.is_empty());
            assert_eq!(load.diagnostics.len(), 1);
            assert_eq!(load.diagnostics[0].path, error.path);
            assert_eq!(load.diagnostics[0].message, error.to_string());
        }
    }
}

#[test]
fn config_typos_include_the_location_and_replacement() {
    for (config, path, replacement) in [
        (
            json!({"PreToolUses": []}),
            "hooks.PreToolUses",
            "PreToolUse",
        ),
        (json!({"BeforeTool": []}), "hooks.BeforeTool", "PreToolUse"),
        (
            pre_tool_use(json!({"type": "htpp", "url": "https://example.test/hook"})),
            "hooks.PreToolUse.0.hooks.0.type",
            "http",
        ),
        (
            pre_tool_use(json!({"comand": "echo ready"})),
            "hooks.PreToolUse.0.hooks.0.comand",
            "command",
        ),
        (
            pre_tool_use(json!({
                "type": "http", "url": "https://example.test/hook", "iff": "Bash"
            })),
            "hooks.PreToolUse.0.hooks.0.iff",
            "if",
        ),
        (
            json!({"PreToolUse": [{"macher": "Bash", "hooks": [{"command": "echo ready"}]}]}),
            "hooks.PreToolUse.0.macher",
            "matcher",
        ),
    ] {
        let error = HooksConfig::from_value_strict(&config).unwrap_err();
        assert_eq!(error.path, path);
        assert!(
            error
                .message
                .contains(&format!("Did you mean {replacement:?}?")),
            "{error}"
        );

        let load = HooksConfig::from_value(&config);
        assert!(load.is_empty());
        assert_eq!(load.diagnostics.len(), 1);
        assert_eq!(load.diagnostics[0].message, error.to_string());
        assert!(load.diagnostics[0].message.contains(path));
    }
}

#[test]
fn timeout_and_if_errors_show_copyable_fixes() {
    let timeout = pre_tool_use(json!({"command": "echo ready", "timeout": 30_000}));
    let error = HooksConfig::from_value_strict(&timeout).unwrap_err();
    assert!(error.message.contains("is in seconds"));
    assert!(error.message.contains("use `\"timeout\": 30`"));

    let unknown_tool = pre_tool_use(json!({"command": "echo ready", "if": "Shell(echo:*)"}));
    let error = HooksConfig::from_value_strict(&unknown_tool).unwrap_err();
    assert!(error.message.contains("Shell"));
    assert!(
        error
            .message
            .contains("Use a supported tool name such as Bash")
    );
}

#[test]
fn failure_policy_defaults_and_overrides_for_each_handler() {
    for handler in [
        json!({"command": "echo hi"}),
        json!({"type": "http", "url": "https://example.test/hook"}),
        json!({"type": "prompt", "prompt": "Check input"}),
    ] {
        let default = HooksConfig::from_value_strict(&pre_tool_use(handler.clone())).unwrap();
        let default = &default.event_groups(HookEvent::PreToolUse)[0].hooks[0];
        assert_eq!(default.enforcement(), HookEnforcement::Advisory);
        assert_eq!(default.on_failure(), HookFailurePolicy::Warn);
        assert!(!default.failure_blocks());

        let mut enforcing = handler.clone();
        enforcing["enforcement"] = json!("enforcing");
        enforcing["on_failure"] = json!("warn");
        let config = HooksConfig::from_value_strict(&pre_tool_use(enforcing)).unwrap();
        let enforcing = &config.event_groups(HookEvent::PreToolUse)[0].hooks[0];
        assert_eq!(enforcing.enforcement(), HookEnforcement::Enforcing);
        assert_eq!(enforcing.on_failure(), HookFailurePolicy::Warn);
        assert!(enforcing.failure_blocks());

        let mut block = handler;
        block["onFailure"] = json!("block");
        let config = HooksConfig::from_value_strict(&pre_tool_use(block)).unwrap();
        let block = &config.event_groups(HookEvent::PreToolUse)[0].hooks[0];
        assert_eq!(block.enforcement(), HookEnforcement::Advisory);
        assert_eq!(block.on_failure(), HookFailurePolicy::Block);
        assert!(block.failure_blocks());
    }
}

#[test]
fn invalid_failure_policy_reports_field_path() {
    for (field, value, code) in [
        ("enforcement", json!(false), "hook_config_invalid_type"),
        ("enforcement", json!("required"), "hook_config_invalid"),
        ("onFailure", json!("ignore"), "hook_config_invalid"),
        ("on_failure", json!(1), "hook_config_invalid_type"),
    ] {
        let mut handler = json!({"command": "echo hi"});
        handler[field] = value;
        let error = HooksConfig::from_value_strict(&pre_tool_use(handler)).unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.path, format!("hooks.PreToolUse.0.hooks.0.{field}"));
    }

    let conflicting = pre_tool_use(json!({
        "command": "echo hi", "onFailure": "warn", "on_failure": "block"
    }));
    let error = HooksConfig::from_value_strict(&conflicting).unwrap_err();
    assert_eq!(error.path, "hooks.PreToolUse.0.hooks.0.on_failure");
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
