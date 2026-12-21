use super::*;

/// Apply the CLI's single-key parser and validation to the active terminal session.
/// Explicit `--approve` is deliberately not accepted: the terminal must not
/// treat a config edit as project-trust consent.
pub(crate) fn terminal_config(
    settings: &SettingsManager,
    command: &str,
    args: &[String],
) -> Result<String, String> {
    let cmd = match command {
        "get" => Command::Get,
        "set" => Command::Set,
        _ => return Err("用法：/config get|set <键> [值] [--scope user|project|local]".into()),
    };
    if args.iter().any(|arg| arg == "--approve") {
        return Err("请先通过项目的信任流程授权。".into());
    }
    let parsed =
        parse_args(cmd, args).map_err(|_| "配置参数无效，请检查键、值与选项。".to_string())?;
    match parsed.operation {
        Operation::Get(key) => {
            let info = get(settings, key, parsed.scope);
            let value = safe_terminal_value(key, &info["value"]);
            Ok(display_value(&value))
        }
        Operation::Set(key, value) => {
            let root = key.split('.').next().unwrap_or("");
            if root.eq_ignore_ascii_case("hookTrust") {
                return Err("请使用受信任钩子的审批流程。".into());
            }
            let output = Output::capture();
            let result = edit(
                settings,
                parsed.scope,
                key,
                Some(value),
                &parsed.expected,
                &output,
            )
            .map_err(|error| {
                format!(
                    "修改设置失败（{}）；请检查设置值、权限和配置策略。",
                    error.code
                )
            })?;
            let mut text = format!(
                "已保存 `{key}`（{}）。部分设置需要重载或重启后生效。",
                result["scope"].as_str().unwrap_or("global")
            );
            let warnings = output.captured_stderr();
            if !warnings.is_empty() {
                text.push_str(&format!("\n{}", kiana_core::redact::redact(&warnings, &[])));
            }
            Ok(text)
        }
        _ => unreachable!(),
    }
}

fn safe_terminal_value(key: &str, value: &Value) -> Value {
    let sensitive = key.split(['.', '[', ']']).any(|part| {
        let normalized = part.to_ascii_lowercase();
        kiana_core::redact::is_sensitive_key(part)
            || matches!(
                normalized.as_str(),
                "auth" | "credentials" | "credential" | "headers" | "env" | "environment"
            )
    });
    if sensitive {
        return Value::String("[redacted]".into());
    }
    match value {
        Value::String(text) => Value::String(kiana_core::redact::redact(text, &[])),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| safe_terminal_value(key, v)).collect())
        }
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, v)| (name.clone(), safe_terminal_value(name, v)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

#[cfg(test)]
mod terminal_config_tests {
    use super::*;

    #[test]
    fn terminal_get_redacts_nested_secrets_and_url_credentials() {
        let value = json!({"headers":{"custom":"secret-value"},"url":"https://alice:password@example.com/path","model":"example"});
        let output = safe_terminal_value("config", &value).to_string();
        assert!(!output.contains("secret-value"));
        assert!(!output.contains("alice:password"));
        assert!(output.contains("example"));
        assert_eq!(
            safe_terminal_value("auth.token", &json!("secret")),
            "[redacted]"
        );
    }

    #[test]
    fn terminal_config_uses_settings_validation_and_never_approves_trust() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let settings = SettingsManager::create(root, root);
        assert!(
            terminal_config(
                &settings,
                "set",
                &["compaction.enabled".into(), "false".into()]
            )
            .is_ok()
        );
        assert_eq!(
            terminal_config(&settings, "get", &["compaction.enabled".into()]).unwrap(),
            "false"
        );
        assert!(
            terminal_config(
                &settings,
                "set",
                &[
                    "compaction.enabled".into(),
                    "true".into(),
                    "--approve".into()
                ]
            )
            .is_err()
        );
        assert!(terminal_config(&settings, "set", &["hookTrust".into(), "[]".into()]).is_err());
    }
}
