//! Preview retry limits without treating an estimate as runtime authority.

use super::*;

pub(super) fn retry_details(
    node: &Value,
    label: &str,
    lines: &mut Vec<String>,
    host: Option<&FleetWorkflowHost>,
) {
    fn member(
        member: &Value,
        label: &str,
        lines: &mut Vec<String>,
        host: Option<&FleetWorkflowHost>,
    ) {
        if let Some(count) = member
            .get("retries")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
        {
            let assessment = host.and_then(|host| preview_retry_safety(host, member));
            let hint = match assessment {
                Some(true) => "按当前配置可自动重试；派出时重新核对实际权限",
                Some(false) => {
                    "按当前配置不会自动重试：权限可能产生外部影响；若宿主确认请求未派出仍可重试，派出时重新核对"
                }
                None => "权限尚不能确定；可能有外部影响或无法确认时不会自动重试，派出时重新核对",
            };
            lines.push(format!("    {label}：最多自动重试 {count} 次；{hint}。"));
        }
    }

    match node_type(node) {
        "agent" => member(node, label, lines, host),
        "fleet" => {
            match node.get("fan_out") {
                Some(Value::Array(members)) => {
                    for (index, item) in members.iter().enumerate() {
                        member(item, &format!("{label} 成员 {}", index + 1), lines, host);
                    }
                }
                Some(item @ Value::Object(_)) => {
                    member(item, &format!("{label} 每个条目"), lines, host);
                }
                _ => {}
            }
            if let Some(item) = node.get("synthesizer_agent") {
                member(item, &format!("{label} 汇总助手"), lines, host);
            }
        }
        "loop" => {
            if let Some(body) = node.get("body").and_then(Value::as_array) {
                for child in body {
                    retry_details(child, &format!("{label}/{}", node_id(child)), lines, host);
                }
            }
        }
        _ => {}
    }
}

fn preview_retry_safety(host: &FleetWorkflowHost, member: &Value) -> Option<bool> {
    let (role, isolation, scope) = static_request(member)?;
    host.preview_agent_retry(role, isolation, &scope)
}

fn static_request(
    member: &Value,
) -> Option<(&str, Option<crate::subagent::IsolationMode>, Vec<String>)> {
    fn literal(value: &Value) -> Option<&str> {
        value.as_str().filter(|text| !text.contains("${"))
    }
    let role = literal(member.get("role")?)?;
    let isolation = match member.get("isolation") {
        Some(value) => Some(crate::subagent::IsolationMode::parse(literal(value)?)?),
        None => None,
    };
    let scope = match member.get("write_scope") {
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| literal(value).map(str::to_owned))
            .collect::<Option<Vec<_>>>()?,
        None => Vec::new(),
        _ => return None,
    };
    Some((role, isolation, scope))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templated_authority_is_never_guessed() {
        for value in [
            serde_json::json!({"role": "${inputs.role}"}),
            serde_json::json!({"role": "scout", "isolation": "${inputs.mode}"}),
            serde_json::json!({"role": "scout", "write_scope": ["${inputs.path}"]}),
            serde_json::json!({"role": "scout", "write_scope": "${inputs.scope}"}),
        ] {
            assert!(static_request(&value).is_none(), "{value}");
        }
        assert!(static_request(&serde_json::json!({"role": "scout"})).is_some());
    }
}
