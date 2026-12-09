use serde_json::Value;

use super::PermissionRule;

impl PermissionRule {
    /// 规则的 JSON 形态（写回 settings 用），与 `rule_from_settings_value_with_diagnostics` 互逆。
    pub fn to_settings_value(&self) -> serde_json::Value {
        let reason = self.reason().map(str::to_string);
        match self {
            Self::Tool {
                pattern, decision, ..
            } => {
                let mut value = serde_json::json!({
                    "tool": pattern,
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::CommandPrefix {
                tokens, decision, ..
            } => {
                let mut value = serde_json::json!({
                    "command": tokens,
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::PathPrefix {
                prefix,
                actions,
                decision,
                ..
            } => {
                let mut value = serde_json::json!({
                    "path": prefix,
                    "decision": decision.as_str(),
                });
                if let Some(actions) = actions {
                    value["actions"] = serde_json::to_value(actions).unwrap_or_default();
                }
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::PathGlob {
                pattern, decision, ..
            } => {
                let mut value = serde_json::json!({
                    "glob": pattern.source(),
                    "actions": pattern.actions(),
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::Domain { host, decision, .. } => {
                let mut value = serde_json::json!({
                    "domain": host,
                    "decision": decision.as_str(),
                });
                if host.starts_with("*.") {
                    value["tool"] = Value::String("web_fetch".into());
                }
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::ExactCommand {
                command, decision, ..
            } => {
                let mut value = serde_json::json!({
                    "command": command,
                    "exact": true,
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::CommandWildcard {
                pattern, decision, ..
            } => {
                let mut value = serde_json::json!({
                    "command": pattern,
                    "wildcard": true,
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::ExactArgv { argv, decision, .. } => {
                // 只写 `argv`：旧版本解析器不认这个键，会丢弃整条规则（fail-closed），
                // 而不是把窄规则误读成前缀规则。
                let mut value = serde_json::json!({
                    "argv": argv,
                    "decision": decision.as_str(),
                });
                if let Some(reason) = reason {
                    value["reason"] = serde_json::Value::String(reason);
                }
                value
            }
            Self::Approved { rule, builtin } => approved_settings_value(rule, *builtin),
        }
    }
}

fn approved_settings_value(rule: &PermissionRule, builtin: bool) -> Value {
    let mut value = rule.to_settings_value();
    if let Some(object) = value.as_object_mut() {
        object.insert("approved".to_string(), serde_json::Value::Bool(true));
        object.insert(
            "origin".to_string(),
            serde_json::Value::String(if builtin { "builtin" } else { "custom" }.into()),
        );
    }
    value
}
